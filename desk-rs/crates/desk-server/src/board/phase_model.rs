//! Модель по фазам задачи и маршрутизатор, который учится на итогах.
//!
//! Настройка проекта `phaseModels { planning, running, review }` (`tuning.rs`): `auto` — как раньше
//! (модель задачи на всех фазах), `router` — маршрутизатор решает по фазе и итогам моделей в проекте,
//! или id модели. На границе фазы (`engine::launch_phase`) модель сессии агента меняется, если нужно:
//! в пределах одной подписки — `set_model` в том же разговоре (контекст цел, передача дел не нужна);
//! через границу подписки — перезапуск с `--resume` на новой модели, как при смене модели владельцем,
//! с записями перед ним (`memory::checkpoint_before`) и передачей дел (`mark_session`).
//! Своя модель задачи, выбранная владельцем, и запасная модель (`failover`) фазой не перебиваются.
//!
//! Итоги моделей ([`stats`]) — из журнала метрик (`metrics::model_stats`: задачи, доля Done, возвраты,
//! цена, время); пока журнал пуст (новый проект, старые задачи) — по задачам доски.
//!
//! [`choose_model`] — для повторной попытки на другой модели (качество: «после 2 возвратов — другая
//! модель»): решение маршрутизатора без моделей из `exclude`.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;
use serde_json::{json, Value};

use crate::model_router::Decision;
use crate::claude_api::SessionStatus;
use crate::Desk;

use super::tuning::PhaseModel;

/// Итоги модели в проекте.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ModelStat {
    pub model: String,
    pub tasks: u64,
    /// Законченных (Done или отменённых).
    pub finished: u64,
    pub done: u64,
    pub success_rate: Option<f64>,
    pub avg_returns: f64,
    /// Средняя цена задачи, $ (нет данных — `None`).
    pub avg_cost: Option<f64>,
    /// Среднее время от старта до Done, мин.
    pub avg_minutes: Option<f64>,
}

fn parse_ts(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&chrono::Utc))
}

/// Итоги моделей по задачам доски проекта (запасной счёт, пока нет журнала метрик).
pub fn stats_from_board(b: &super::BoardFile) -> Vec<ModelStat> {
    #[derive(Default)]
    struct Acc {
        tasks: u64,
        finished: u64,
        done: u64,
        returns: u64,
        minutes: Vec<f64>,
    }
    let mut acc: BTreeMap<String, Acc> = BTreeMap::new();
    for t in &b.tasks {
        let Some(model) = t.launched_model.clone().filter(|m| !m.is_empty()) else { continue };
        let a = acc.entry(model).or_default();
        a.tasks += 1;
        a.returns += t.review_rounds as u64;
        let done_at = t.history.iter().rev().find(|h| h.text.contains("в Done")).map(|h| h.at.clone());
        if t.status == "done" {
            a.finished += 1;
            // Отменённая задача уходит в Done без слияния — не успех.
            if !t.history.iter().any(|h| h.kind == "cancel" || h.text.contains("отменена")) {
                a.done += 1;
            }
            let start = t.history.iter().find(|h| h.kind == "phase").map(|h| h.at.clone()).unwrap_or_else(|| t.created_at.clone());
            if let (Some(s), Some(e)) = (parse_ts(&start), done_at.as_deref().and_then(parse_ts)) {
                a.minutes.push((e - s).num_seconds().max(0) as f64 / 60.0);
            }
        }
    }
    acc.into_iter()
        .map(|(model, a)| ModelStat {
            model,
            tasks: a.tasks,
            finished: a.finished,
            done: a.done,
            success_rate: (a.finished > 0).then(|| a.done as f64 / a.finished as f64),
            avg_returns: if a.tasks > 0 { a.returns as f64 / a.tasks as f64 } else { 0.0 },
            avg_cost: None,
            avg_minutes: (!a.minutes.is_empty()).then(|| a.minutes.iter().sum::<f64>() / a.minutes.len() as f64),
        })
        .collect()
}

/// Итоги моделей проекта за 90 дней: из журнала метрик (`metrics::model_stats`, с ценой и временем
/// работы модели); пока журнал пуст — по задачам доски.
pub fn stats(desk: &Desk, pid: &str) -> Vec<ModelStat> {
    let since = (chrono::Utc::now() - chrono::Duration::days(90)).timestamp_millis();
    let from_metrics: Vec<ModelStat> = desk
        .board
        .metrics
        .model_stats(pid, since)
        .into_iter()
        .filter(|m| m.kind.is_none() && m.tasks > 0)
        .map(|m| ModelStat {
            model: m.model,
            tasks: m.tasks,
            finished: m.finished,
            done: m.done,
            success_rate: m.success_rate,
            avg_returns: m.avg_returns,
            avg_cost: (m.tokens.cost > 0.0).then_some(m.avg_cost),
            avg_minutes: (m.avg_ms > 0.0).then(|| m.avg_ms / 60_000.0),
        })
        .collect();
    if from_metrics.is_empty() {
        stats_from_board(&desk.board.get(pid))
    } else {
        from_metrics
    }
}

/// Сжато для промпта маршрутизатора: `{m, n, ok, ret, usd?, min?}`, самые опытные модели первыми, до 12.
pub fn stats_json(list: &[ModelStat]) -> Vec<Value> {
    let r2 = |x: f64| (x * 100.0).round() / 100.0;
    let mut v: Vec<&ModelStat> = list.iter().filter(|s| s.tasks > 0).collect();
    v.sort_by(|a, b| b.tasks.cmp(&a.tasks).then(a.model.cmp(&b.model)));
    v.into_iter()
        .take(12)
        .map(|s| {
            let mut o = json!({ "m": s.model, "n": s.tasks, "ret": r2(s.avg_returns) });
            if let Some(ok) = s.success_rate {
                o["ok"] = json!(r2(ok));
            }
            if let Some(c) = s.avg_cost {
                o["usd"] = json!(r2(c));
            }
            if let Some(m) = s.avg_minutes {
                o["min"] = json!(m.round());
            }
            o
        })
        .collect()
}

/// Решение маршрутизатора для задачи на фазе, без моделей `exclude` (повтор на другой модели после
/// возвратов). Ничего не сохраняет у задачи — только журнал маршрутизатора.
pub async fn choose_model(desk: &Arc<Desk>, pid: &str, task_id: &str, phase: &str, exclude: &[String]) -> anyhow::Result<Decision> {
    let ctx = super::engine::ctx(desk, pid)?;
    let b = desk.board.get(pid);
    let t = b.task(task_id).cloned().ok_or_else(|| anyhow::anyhow!("Задачи {task_id} нет на доске"))?;
    let mut rt = crate::model_router::router_task(&ctx.work, &super::engine::to_agtx(&b, &t));
    rt.phase = phase.to_string();
    rt.model_stats = stats_json(&stats(desk, pid));
    let mut rctx = crate::model_router::gather(desk).await;
    for m in rctx.models.iter_mut() {
        if exclude.iter().any(|x| x.eq_ignore_ascii_case(&m.id)) {
            m.available = false;
        }
    }
    let d = crate::model_router::decide_in(desk, pid, &rt, &rctx).await;
    crate::model_router::log(&desk.paths.data_dir, pid, Some(task_id), &format!("{} [фаза {phase}]", t.title), &d);
    Ok(d)
}

/// Модель для фазы по настройке проекта; `None` — не менять.
pub async fn target(desk: &Arc<Desk>, pid: &str, task_id: &str, phase: &str) -> Option<String> {
    let want = super::tuning::get(desk, pid).phase_models.for_phase(phase).clone();
    if want == PhaseModel::Auto {
        return None;
    }
    let t = desk.board.task(pid, task_id).ok()?;
    // Запасная модель (своя недоступна) и своя модель задачи от владельца — главнее фазы.
    // …и модель повтора после возвратов с ворот качества (`quality/`).
    if t.failover_model.as_deref().is_some_and(|m| !m.is_empty()) || t.retry_model.as_deref().is_some_and(|m| !m.is_empty()) {
        return None;
    }
    let own = desk.task_models.project(pid).tasks.get(task_id).cloned().filter(|m| !m.is_empty() && m != crate::task_models::AUTO);
    if own.is_some() {
        return None;
    }
    match want {
        PhaseModel::Model(m) => Some(m),
        PhaseModel::Router => choose_model(desk, pid, task_id, phase, &[]).await.ok().and_then(|d| d.model.filter(|_| !d.fallback)),
        PhaseModel::Auto => None,
    }
}

/// На границе фазы: перевести сессию агента на модель фазы. Возвращает id сессии (новый, если
/// пришлось перезапустить процесс под другую подписку).
pub async fn apply(desk: &Arc<Desk>, pid: &str, task_id: &str, sid: &str, phase: &str) -> String {
    let phase = match phase {
        "planning" | "running" | "review" => phase.to_string(),
        _ => desk.board.task(pid, task_id).map(|t| t.status).unwrap_or_default(),
    };
    let Some(model) = target(desk, pid, task_id, &phase).await else { return sid.to_string() };
    let backend = desk.claude();
    let Some(state) = backend.session(sid) else { return sid.to_string() };
    let from = state.model.clone().unwrap_or_else(|| desk.config().board.default_model.clone());
    if from == model {
        return sid.to_string();
    }
    let note = format!("модель фазы {phase}: {from} → {model}");
    let role = crate::last_model::role_key(&state);
    let restart = crate::failover::needs_restart(&state, state.model.as_deref(), Some(&model)) && state.status == SessionStatus::Idle;
    let result: anyhow::Result<String> = async {
        if restart {
            // Новый процесс с тем же разговором: записи — до разрыва, передача дел — в сообщение фазы.
            let agent = super::memory::Agent::Task(task_id.to_string());
            super::memory::checkpoint_before(desk, pid, &agent, "перед сменой модели на фазу").await;
            super::memory::mark_session(desk, &state, &note);
            desk.last_models.record(state.sdk_session_id.as_deref(), pid, role, Some(&model), "phase");
            desk.board.update_task(pid, task_id, |t| t.session_id = None)?;
            backend.close_session(sid).await;
            let ctx = super::engine::ctx(desk, pid)?;
            Ok(super::engine::ensure_task_session(desk, &ctx, task_id).await?.id)
        } else {
            backend.set_model(sid, Some(model.clone())).await.map_err(|e| anyhow::anyhow!("{e}"))?;
            desk.last_models.record(state.sdk_session_id.as_deref(), pid, role, Some(&model), "phase");
            Ok(sid.to_string())
        }
    }
    .await;
    match result {
        Ok(id) => {
            desk.board.log(pid, task_id, "model", &note);
            id
        }
        Err(e) => {
            desk.board.log(pid, task_id, "model", &format!("{note}: не вышло ({e:#}) — фаза на прежней модели"));
            // Сессию могли уже закрыть — поднять снова на прежней.
            match backend.session(sid).filter(|s| !matches!(s.status, SessionStatus::Closed | SessionStatus::Error)) {
                Some(_) => sid.to_string(),
                None => match super::engine::ctx(desk, pid) {
                    Ok(ctx) => super::engine::ensure_task_session(desk, &ctx, task_id).await.map(|s| s.id).unwrap_or_else(|_| sid.to_string()),
                    Err(_) => sid.to_string(),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests;
