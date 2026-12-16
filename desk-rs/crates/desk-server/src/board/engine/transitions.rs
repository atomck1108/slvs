//! Переходы фаз задачи: ручные переходы, остановка, очистка истории, автопуть, удаление.

use super::*;

/// Переход задачи (имена — как у agtx). `owner` — нажатие владельца в панели.
pub async fn move_task(desk: &Arc<Desk>, pid: &str, id: &str, action: &str, owner: bool) -> anyhow::Result<Value> {
    let ctx = ctx(desk, pid)?;
    let t = desk.board.task(pid, id)?;
    if t.agtx.is_some() {
        bail!("Задача из agtx: ведите её на доске agtx, пока агент не закончит");
    }
    let launches = matches!(action, "research" | "move_to_planning" | "move_to_running" | "move_to_review" | "resume")
        || (action == "move_forward" && matches!(t.status.as_str(), "backlog" | "planning" | "running"));
    if t.frozen && launches {
        if t.curator {
            bail!("Задачу делает куратор: сначала верните её агенту (take_task take: false или «Разморозить»)");
        }
        bail!("Задача заморожена: сначала разморозьте её");
    }
    if launches {
        super::super::schedule::prepare(desk, pid).await;
    }
    let (result, launch) = {
        let _g = desk.board.lock_for(pid).await;
        let (status, phase): (&str, Option<&str>) = match (action, t.status.as_str()) {
            ("research" | "move_to_planning", "backlog") => ("planning", Some("planning")),
            ("move_to_running", "backlog" | "planning") => ("running", Some("running")),
            ("move_to_review", "running" | "planning") => ("review", Some("review")),
            ("move_forward", "backlog") => ("planning", Some("planning")),
            ("move_forward", "planning") => ("running", Some("running")),
            ("move_forward", "running") => ("review", Some("review")),
            ("move_forward" | "move_to_done", _) if t.status != "done" => {
                drop(_g);
                return finish(desk, &ctx, id, false, owner).await;
            }
            ("move_to_done_and_merge", s) if s != "done" => {
                drop(_g);
                // Куратор вливает сам — те же ворота качества, что у автопути (владелец — без них).
                if !owner {
                    if let Some(v) = super::super::quality::gate_for_curator(desk, &ctx, id).await? {
                        return Ok(v);
                    }
                }
                let r = finish(desk, &ctx, id, true, owner).await;
                super::super::gate_resume::clear(desk, pid, id);
                return r;
            }
            ("resume", s) if s != "backlog" => ("running", Some("resume")),
            ("escalate_to_user", _) => {
                desk.board.update_task(pid, id, |t| {
                    t.phase_status = Some("blocked".into());
                    t.blocked_reason = Some(super::super::decisions::OWNER_REASON.into());
                })?;
                super::super::decisions::task_escalated(desk, pid, id);
                changed(desk, pid);
                return Ok(json!({ "ok": true, "status": t.status }));
            }
            _ => bail!("Переход {action} из {} не делается", t.status),
        };
        // Маленькая задача (размер из `skipPlanningFor`) — сразу Running (`schedule.rs`).
        let (status, phase) = super::super::schedule::skip_planning(desk, pid, &t, status, phase);
        if action == "resume" && t.status == "done" {
            // Done без worktree: заводим его заново от ветки задачи.
            desk.board.update_task(pid, id, |t| t.worktree = None)?;
        }
        desk.board.update_task(pid, id, |t| t.status = status.into())?;
        desk.board.log(pid, id, "move", &format!("{} → {status}", t.status));
        let reserved = match phase {
            Some(p) => reserve_phase(desk, &ctx, id, p).inspect_err(|e| {
                let _ = desk.board.update_task(pid, id, |t| {
                    t.phase_status = Some("failed".into());
                    t.blocked_reason = Some(format!("{e:#}"));
                });
            })?,
            None => false,
        };
        changed(desk, pid);
        let queued = phase.is_some() && !reserved;
        (json!({ "ok": true, "status": status, "queued": queued }), phase.filter(|_| reserved))
    };
    // Фаза запускается уже без замка проекта: соседние переходы не ждут долгого старта сессии.
    if let Some(p) = launch {
        let r = launch_phase(desk, &ctx, id, p, None).await;
        changed(desk, pid);
        r?;
    }
    Ok(result)
}

/// Остановить агента: прервать ход, закрыть сессию, снять из очереди.
pub async fn cancel_task(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    if let Some(s) = alive(desk, t.session_id.as_deref()) {
        let _ = desk.claude().interrupt(&s.id).await;
        if let Some(h) = desk.board.watchers.lock().unwrap().remove(&s.id) {
            h.abort();
        }
        desk.claude().close_session(&s.id).await;
    }
    desk.board.update_task(pid, id, |t| {
        t.pending_phase = None;
        t.phase_status = Some("exited".into());
        t.blocked_reason = Some("остановлена".into());
    })?;
    desk.board.log(pid, id, "cancel", "остановлена");
    // Кэш сборки отменённой задачи — сразу с диска (`warm/`).
    super::super::warm::on_task_cancelled(desk, pid, &t);
    changed(desk, pid);
    let (desk2, pid2) = (desk.clone(), pid.to_string());
    tokio::spawn(async move { schedule(&desk2, &pid2).await });
    Ok(json!({ "ok": true }))
}

/// «Очистить историю» чата задачи: прежний разговор агента уходит в старые чаты проекта, у
/// задачи — новый; текущая фаза (Planning, Running, Review) начинается заново. Пока агент
/// работает (идёт ход) — нельзя: сначала «Стоп». Возвращает id прежнего разговора.
/// `keep_turns` — новому разговору агента передать дела с выжимкой прежнего (не «удалить совсем»).
pub async fn reset_task_chat(desk: &Arc<Desk>, pid: &str, id: &str, keep_turns: bool) -> anyhow::Result<(Value, Option<String>)> {
    let t = desk.board.task(pid, id)?;
    if t.agtx.is_some() {
        bail!("Задача из agtx: ведите её на доске agtx");
    }
    let live = alive(desk, t.session_id.as_deref());
    let running = live.as_ref().is_some_and(|s| s.turn.is_some() || s.status == crate::claude_api::SessionStatus::Running);
    if running || t.phase_status.as_deref() == Some("working") {
        bail!("Агент задачи сейчас работает: сначала остановите его («Стоп»), потом очищайте историю");
    }
    let old = live.as_ref().and_then(|s| s.sdk_session_id.clone()).or(t.sdk_session_id.clone());
    {
        let _g = desk.board.lock_for(&format!("{pid}#task#{id}")).await;
        if let Some(s) = live {
            if let Some(h) = desk.board.watchers.lock().unwrap().remove(&s.id) {
                h.abort();
            }
            desk.claude().close_session(&s.id).await;
        }
        let phase = matches!(t.status.as_str(), "planning" | "running" | "review").then(|| t.status.clone());
        desk.board.update_task(pid, id, |t| {
            t.session_id = None;
            t.sdk_session_id = None;
            t.sdk_model = None;
            t.launched_model = None;
            t.blocked_reason = None;
            match &phase {
                Some(p) => {
                    t.pending_phase = Some(p.clone());
                    t.phase_status = Some("queued".into());
                    t.phase_at = Some(store::now());
                }
                None => {
                    t.pending_phase = None;
                    t.phase_status = None;
                }
            }
        })?;
    }
    desk.board.tracks.lock().unwrap().remove(&(pid.to_string(), id.to_string()));
    desk.board.log(pid, id, "reset", &format!("история чата очищена (прежний разговор {} — в старых чатах)", old.as_deref().unwrap_or("—")));
    if let Some(o) = old.as_deref().filter(|_| keep_turns) {
        let agent = super::super::memory::Agent::Task(id.to_string());
        super::super::memory::attach_turns(desk, pid, &agent, o, "").await;
        super::super::memory::mark_handoff(desk, pid, &agent, "владелец очистил историю чата задачи («Очистить историю»): разговор начат заново, ниже — выжимка прежнего");
    }
    changed(desk, pid);
    let (desk2, pid2) = (desk.clone(), pid.to_string());
    tokio::spawn(async move { schedule(&desk2, &pid2).await });
    Ok((json!({ "ok": true, "restarted": matches!(t.status.as_str(), "planning" | "running" | "review") && !t.frozen }), old))
}

/// Автопуть у проекта: задачи сами идут до Done (git `merge` и `autoComplete` проекта, иначе `board.autoComplete`).
pub fn auto_on(desk: &Desk, ctx: &ProjectCtx) -> bool {
    ctx.git == GitPolicy::Merge && ctx.work.auto_complete.or(desk.config().board.auto_complete).unwrap_or(true)
}

/// Вернуть задачу на этап (`running`) с сообщением фазы и пояснением (ревью «не готово»,
/// конфликт слияния). Фаза — без замка проекта, как обычный запуск.
pub(in super::super) async fn back_to(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, status: &str, extra: &str) -> anyhow::Result<()> {
    let reserved = {
        let _g = desk.board.lock_for(&ctx.id).await;
        // Влитую задачу (Done) не возвращает ничто — даже итог, пришедший вместе со слиянием.
        let mut done = false;
        desk.board.update_task(&ctx.id, id, |t| {
            done = t.status == "done";
            if !done {
                t.status = status.into();
            }
        })?;
        if done {
            desk.board.log(&ctx.id, id, "gate", &format!("задача уже в Done — в {status} не возвращаю"));
            return Ok(());
        }
        reserve_phase(desk, ctx, id, status)?
    };
    changed(desk, &ctx.id);
    if reserved {
        launch_phase(desk, ctx, id, status, Some(extra)).await?;
    } else {
        // Ждёт места: пояснение уйдёт с фазой, когда очередь её запустит.
        desk.board.log(&ctx.id, id, "auto", extra);
    }
    Ok(())
}

pub(in super::super) fn stop_auto(desk: &Desk, pid: &str, id: &str, why: &str) {
    // Запоздалый автопереход по старому снимку задачи (сессия уже закрыта слиянием) не трогает
    // задачу, которая тем временем ушла в Done: иначе влитая висит в «Ждут тебя» с blocked.
    let stopped = desk.board.update_task(pid, id, |t| {
        if t.status == "done" {
            return false;
        }
        t.phase_status = Some("blocked".into());
        t.phase_at = Some(store::now());
        t.blocked_reason = Some(why.into());
        true
    });
    if !matches!(stopped, Ok(true)) {
        return;
    }
    desk.board.log(pid, id, "auto", why);
    desk.board.metrics.outcome(pid, id, "failed");
    changed(desk, pid);
}

/// Автопуть после законченного хода фазы: Planning → Running → Review → (ИТОГ: готово) слияние
/// → Done. «Не готово» — обратно в Running с причиной; конфликт слияния — агенту (до
/// `autoMergeRetries` раз), дальше задача встаёт и куратор получает заметку. Владелец не жмёт ничего.
pub async fn auto_advance(desk: Arc<Desk>, pid: String, id: String, report: String) {
    let Ok(ctx) = ctx(&desk, &pid) else { return };
    if !auto_on(&desk, &ctx) {
        // git ask: коммиты не по правилам — агенту с замечанием, без переписывания истории.
        super::super::conventions::on_review_ask(&desk, &ctx, &id, &report).await;
        return;
    }
    let Ok(t) = desk.board.task(&pid, &id) else { return };
    if t.frozen || t.agtx.is_some() || t.phase_status.as_deref() != Some("ready") || t.pending_phase.is_some() {
        return;
    }
    // Автопереход — информационное событие; «встала» — требует куратора (`wake.rs`).
    let note = |what: String| {
        let (desk, pid, id) = (desk.clone(), pid.clone(), id.clone());
        let kind = if what.contains("встала") { super::super::wake::Wake::Act } else { super::super::wake::Wake::Info };
        async move { session::curator_note(&desk, &pid, &id, &what, kind).await }
    };
    // Сильная модель (`prompt_tier.rs`) заканчивает Running вердиктом сама: отдельного хода Review
    // нет, единственная проверка готовности — ворота панели (независимое ревью по критериям).
    // Вердикта нет — прежний путь через фазу Review (она его и попросит).
    let verdict = super::super::prompts::review_verdict(&report);
    if t.status == "running" && verdict.is_some() && skips_review(super::super::prompt_tier::for_task(&desk, &pid, &id)) {
        if verdict == Some(Ok(())) {
            {
                let _g = desk.board.lock_for(&pid).await;
                let _ = desk.board.update_task(&pid, &id, |t| t.status = "review".into());
            }
            desk.board.log(&pid, &id, "move", "running → review (ИТОГ в Running: без хода Review, сразу ворота качества)");
            changed(&desk, &pid);
            note("работа готова → ворота качества (сама, без хода Review)".into()).await;
        }
        on_verdict(&desk, &ctx, &t, verdict).await;
        changed(&desk, &pid);
        return;
    }
    match t.status.as_str() {
        "planning" | "running" => {
            let (action, what) = if t.status == "planning" { ("move_to_running", "план готов → Running (сама)") } else { ("move_to_review", "работа готова → Review (сама)") };
            match move_task(&desk, &pid, &id, action, false).await {
                Ok(_) => note(what.into()).await,
                Err(e) => stop_auto(&desk, &pid, &id, &format!("автопереход не удался: {e:#}")),
            }
        }
        "review" => match verdict {
            Some(v) => on_verdict(&desk, &ctx, &t, Some(v)).await,
            None if t.review_rounds == 0 => {
                // Вердикта нет — попросить его в той же сессии (один раз).
                let _ = desk.board.update_task(&pid, &id, |t| t.review_rounds = 1);
                let _ = send_to_task(&desk, &pid, &id, "Закончи ревью вердиктом последней строкой: «ИТОГ: готово» или «ИТОГ: не готово — <что осталось>».", &[], "панель").await;
            }
            None => {
                stop_auto(&desk, &pid, &id, "ревью без вердикта «ИТОГ: …»");
                note("ревью закончилось без вердикта «ИТОГ: …» — встала".into()).await;
            }
        },
        _ => {}
    }
    changed(&desk, &pid);
}

/// Класс модели без отдельного хода Review: сильная (короткие промпты). `promptProfile: full`
/// делает класс `Detailed` — прежний путь Running → Review.
pub(in super::super) fn skips_review(tier: super::super::prompt_tier::Tier) -> bool {
    tier == super::super::prompt_tier::Tier::Short
}

/// Вердикт агента «ИТОГ: …»: «готово» — ещё не слияние (синхронизация с базой, проверки и
/// независимое ревью панели, `quality/`); «не готово» — обратно в Running с причиной.
async fn on_verdict(desk: &Arc<Desk>, ctx: &ProjectCtx, t: &Task, verdict: Option<Result<(), String>>) {
    let (pid, id) = (ctx.id.as_str(), t.id.as_str());
    match verdict {
        Some(Ok(())) => {
            if super::super::quality::gate_auto(desk, ctx, id).await {
                auto_merge(desk, ctx, t).await;
            }
        }
        Some(Err(why)) => {
            desk.board.metrics.ret(pid, id, super::super::metrics::RET_SELF_REVIEW, &why);
            let _ = desk.board.update_task(pid, id, |t| t.review_rounds += 1);
            super::super::quality::send_back(desk, ctx, id, "auto", &format!("самопроверка: не готово — {why}"), &format!("Твой вердикт «ИТОГ: не готово — {why}». Доделай это и закоммить.")).await;
        }
        None => {}
    }
}

/// Удалить задачу: агент закрывается, чистый worktree убирается, ветка остаётся.
pub async fn delete_task(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<Value> {
    let ctx = ctx(desk, pid)?;
    let t = desk.board.task(pid, id)?;
    close_out(desk, &ctx, &t).await;
    desk.board.update(pid, |b| {
        b.tasks.retain(|x| x.id != id);
        b.grants.retain(|g| g.a != id && g.b != id);
        for x in &mut b.tasks {
            x.deps.retain(|d| d != id);
        }
    })?;
    desk.task_models.prune(pid, &desk.board.get(pid).tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>());
    desk.board.tracks.lock().unwrap().remove(&(pid.to_string(), id.to_string()));
    desk.board.memory.forget_task(pid, id);
    changed(desk, pid);
    Ok(json!({ "ok": true }))
}
