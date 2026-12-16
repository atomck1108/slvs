//! Возвраты задачи агенту, перезапуск на другой модели, конфликт с базой.

use super::*;

// ---------- возвраты и другая модель ----------

/// Модель, на которой агент работает сейчас: запасная, перезапуска, запуска; после выбора модели
/// владельцем (поля очищены, нового запуска ещё не было) — живой сессии или своя задачи.
pub(super) fn current_model(desk: &Desk, pid: &str, t: &Task) -> String {
    t.failover_model
        .clone()
        .or(t.retry_model.clone())
        .or(t.launched_model.clone())
        .filter(|m| !m.is_empty())
        .or_else(|| alive(desk, t.session_id.as_deref()).and_then(|s| s.model).filter(|m| !m.is_empty()))
        .unwrap_or_else(|| session::own_model(desk, pid, &t.id, false))
}

/// Маршрут модели: `claude`, `cursor`, `bothub`, `other`.
fn route(m: &str) -> &'static str {
    crate::provider_health::route_key(Some(m))
}

/// `retry_model` уводит задачу на другого провайдера, хотя своя модель доступна: такой перезапуск
/// не нужен (модель из `retryModels` проекта — выбор владельца, её не трогаем).
pub async fn retry_strays(desk: &Arc<Desk>, pid: &str, retry: &str, own: &str) -> bool {
    if route(retry) == route(own) || QualityConfig::for_project(desk, pid).retry_models.iter().any(|m| m == retry) {
        return false;
    }
    let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
    desk.failover.unavailable_now(&*env, Some(own), crate::failover::Role::Task).await.is_none()
}

/// Крючок выбора другой модели: `retryModels` проекта; иначе маршрутизатор на фазу Running без
/// текущей модели (`phase_model::choose_model`); иначе доступные модели цепочки `task` (`failover.rs`).
/// Первая, что не `current`. `keep_provider` (перезапуск агента): из запасной цепочки, пока своя
/// модель задачи доступна, — только того же провайдера (на Cursor у агента может не быть шелла и MCP).
pub async fn other_model(desk: &Arc<Desk>, pid: &str, task_id: &str, current: Option<&str>, q: &QualityConfig, keep_provider: bool) -> Option<String> {
    let differs = |m: &String| Some(m.as_str()) != current && !m.is_empty();
    if !q.retry_models.is_empty() {
        return q.retry_models.iter().find(|m| differs(m)).cloned();
    }
    if desk.config().router.enabled {
        let exclude: Vec<String> = current.map(String::from).into_iter().collect();
        if let Ok(d) = super::super::phase_model::choose_model(desk, pid, task_id, "running", &exclude).await {
            if let Some(m) = d.model.filter(|m| differs(m) && !d.fallback) {
                return Some(m);
            }
        }
    }
    let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
    let usable = desk.failover.usable(&*env, pid, crate::failover::Role::Task).await;
    let own = session::own_model(desk, pid, task_id, desk.claude_stop.stopped_until().await.is_some());
    let own_ok = keep_provider && desk.failover.unavailable_now(&*env, Some(&own), crate::failover::Role::Task).await.is_none();
    usable.into_iter().find(|m| differs(m) && (!own_ok || route(m) == route(&own)))
}

/// Закрыть живую сессию агента (без заметки «агент вышел»): следующий запуск — новая сессия на
/// новой модели (`--resume`, если провайдер тот же).
pub(in crate::board) async fn close_agent(desk: &Arc<Desk>, t: &Task) {
    if let Some(s) = alive(desk, t.session_id.as_deref()) {
        let _ = desk.claude().interrupt(&s.id).await;
        if let Some(h) = desk.board.watchers.lock().unwrap().remove(&s.id) {
            h.abort();
        }
        desk.claude().close_session(&s.id).await;
    }
}

/// Причина провала — недоступный шелл или инструменты агента (запасная модель без вызова
/// инструментов, «cannot run on the gateway host»), а не код задачи.
pub fn no_tools_reason(text: &str) -> bool {
    const MARKS: [&str; 22] = [
        "gateway host",
        "нет шелла",
        "без шелла",
        "шелл недоступ",
        "шелл не работает",
        "нет доступа к шеллу",
        "нет доступа к bash",
        "bash недоступ",
        "bash не работает",
        "shell недоступ",
        "shell unavailable",
        "shell is not available",
        "no shell",
        "cannot run shell",
        "нет инструментов",
        "инструменты недоступ",
        "без инструментов",
        "tools unavailable",
        "no tools available",
        "mcp недоступ",
        "нет mcp",
        "без mcp",
    ];
    let t = text.to_lowercase();
    MARKS.iter().any(|m| t.contains(m))
}

/// Вернуть задачу в Running после провала ревью или проверок. `returns` растёт; каждые
/// `retryOtherModelAfter` возвратов подряд — перезапуск на другой модели; больше `maxReturns` —
/// задача встаёт, куратору — сводка, почему не проходит.
pub async fn send_back(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, kind: &str, why: &str, extra: &str) {
    let pid = ctx.id.as_str();
    let q = QualityConfig::for_project(desk, pid);
    let Ok(t) = desk.board.task(pid, id) else { return };
    let returns = t.returns + 1;
    // Влитую задачу ничто не возвращает: запоздалый провал — только в журнал (проверка и счёт —
    // одним обновлением, чтобы слияние не проскочило между ними).
    let mut done = false;
    let _ = desk.board.update_task(pid, id, |t| {
        done = t.status == "done";
        if done {
            return;
        }
        t.returns = returns;
        let mut run = t.quality.clone().unwrap_or_default();
        run.reasons.push(format!("{}: {}", kind, store::clip(why, 600)));
        let n = run.reasons.len();
        if n > 5 {
            run.reasons.drain(..n - 5);
        }
        t.quality = Some(run);
    });
    if done {
        desk.board.log(pid, id, "gate", &format!("{why} — задача уже в Done, возврата нет"));
        return;
    }
    // Метрики возвратов (`metrics/`): самопроверку агента считает engine, здесь — ворота панели.
    match kind {
        "check" => desk.board.metrics.ret(pid, id, super::super::metrics::RET_CHECK, why),
        "review" => desk.board.metrics.ret(pid, id, super::super::metrics::RET_REVIEW, why),
        _ => {}
    }
    // Два провала подряд из-за недоступного шелла или инструментов: дело не в коде задачи, а в
    // сессии агента (запасная модель без вызова инструментов) — возвраты не помогут.
    let t2 = desk.board.task(pid, id).unwrap_or_else(|_| t.clone());
    let reasons = t2.quality.as_ref().map(|r| r.reasons.as_slice()).unwrap_or_default();
    if returns >= 2 && reasons.len() >= 2 && reasons[reasons.len() - 2..].iter().all(|r| no_tools_reason(r)) {
        let model = current_model(desk, pid, &t2);
        let stop = format!("у агента нет шелла/инструментов на модели {model} ({returns}-й провал подряд по той же причине) — нужна новая сессия");
        engine::stop_auto(desk, pid, id, &stop);
        desk.board.log(pid, id, "retry", &stop);
        let note = format!(
            "встала: {returns}-й раз подряд «не готово», потому что у агента нет шелла или инструментов (модель {model}) — код задачи ни при чём, новые возвраты не помогут. Нужна новая сессия: move_task resume с model (своя модель, например {}) или «Очистить историю» задачи.\nПоследняя причина: {}",
            session::own_model(desk, pid, id, false),
            store::clip(why, 400)
        );
        session::curator_note(desk, pid, id, &note, true).await;
        return;
    }
    if returns > q.max_returns {
        let t = desk.board.task(pid, id).unwrap_or(t);
        let reasons = t.quality.as_ref().map(|r| r.reasons.iter().map(|x| format!("- {x}")).collect::<Vec<_>>().join("\n")).unwrap_or_default();
        let stop = format!("{returns}-й провал подряд ({why}) — встала");
        engine::stop_auto(desk, pid, id, &stop);
        desk.board.log(pid, id, "retry", &format!("{stop}; модель {}", current_model(desk, pid, &t)));
        let summary = format!(
            "не проходит ворота качества {returns} раз подряд — встала, реши, что дальше (уточнить задачу, разбить, другая модель, к владельцу).\nМодель: {}.\nПричины по порядку:\n{reasons}\nПоследний вывод:\n{}",
            current_model(desk, pid, &t),
            tail(extra, 2500)
        );
        session::curator_note(desk, pid, id, &summary, true).await;
        return;
    }
    // Предел возвратов агенту виден (иначе он не может по нему планировать): после него задача встаёт.
    let mut extra = format!(
        "{extra}{}\n\nReturn {returns} of {}: past the limit the task stops and goes to the curator.",
        super::super::qa::on_return(desk, pid, id, super::super::qa::kind_of(kind), why).await,
        q.max_returns
    );
    if q.retry_other_model_after > 0 && returns % q.retry_other_model_after == 0 {
        let cur = current_model(desk, pid, &t);
        match other_model(desk, pid, id, Some(&cur), &q, true).await {
            Some(m) => {
                close_agent(desk, &t).await;
                let _ = desk.board.update_task(pid, id, |t| {
                    t.retry_model = Some(m.clone());
                    t.session_id = None;
                });
                desk.board.log(pid, id, "retry", &format!("{returns}-й возврат подряд → перезапуск на {m} (была {cur})"));
                extra = format!("[панель] Задача возвращается {returns}-й раз подряд — агент перезапущен на другой модели ({m}); прежний разговор и план выше.\n\n{extra}");
            }
            None => desk.board.log(pid, id, "retry", &format!("{returns}-й возврат подряд, другой доступной модели нет — остаётся {cur}")),
        }
    }
    session::curator_note(desk, pid, id, &format!("{why} → обратно в Running (сама), возврат {returns} из {}", q.max_returns), super::super::wake::Wake::Act).await;
    if let Err(e) = engine::back_to(desk, ctx, id, "running", &extra).await {
        engine::stop_auto(desk, pid, id, &format!("не вернулась в работу: {e:#}"));
    }
    changed(desk, pid);
}

/// Конфликт с базой или незакоммиченное перед проверками: агенту, как конфликт слияния
/// (до `board.autoMergeRetries` раз), дальше задача встаёт.
pub(super) async fn conflict_back(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, why: &str, extra: &str) {
    let pid = ctx.id.as_str();
    let Ok(t) = desk.board.task(pid, id) else { return };
    desk.board.metrics.ret(pid, id, super::super::metrics::RET_MERGE, why);
    let extra = format!("{extra}{}", super::super::qa::on_return(desk, pid, id, super::super::metrics::RET_MERGE, why).await);
    let extra = extra.as_str();
    let attempts = t.merge_attempts + 1;
    let _ = desk.board.update_task(pid, id, |x| x.merge_attempts = attempts);
    if attempts > desk.config().board.auto_merge_retries {
        engine::stop_auto(desk, pid, id, &format!("не влилась после {} попыток: {why}", attempts - 1));
        session::curator_note(desk, pid, id, &format!("не вливается ({why}) — встала, нужен ты или владелец"), true).await;
        return;
    }
    session::curator_note(desk, pid, id, &format!("перед слиянием: {why} → агенту на исправление, попытка {attempts}"), super::super::wake::Wake::Act).await;
    if let Err(e) = engine::back_to(desk, ctx, id, "running", extra).await {
        engine::stop_auto(desk, pid, id, &format!("не вернулась в работу после конфликта: {e:#}"));
    }
}
