//! Очередь и запуск фаз: место под фазу (`maxParallel`, зависимости), запуск сессии, продолжение после перезапуска.

use super::*;

/// Задачи, у которых сейчас идёт ход агента (без слотов предпланирования, `schedule.rs`).
fn working(b: &store::BoardFile) -> usize {
    super::super::schedule::running_used(b)
}

/// Занять место под фазу (под замком проекта, быстро): нет места или зависимости не готовы —
/// фаза ждёт в очереди. `Ok(true)` — место занято (`working`), фазу запускает [`launch_phase`]
/// уже без замка проекта: запуск сессии (worktree, прогрев, процесс CLI) бывает долгим, и
/// держать на нём замок значило вешать все переходы доски.
pub(super) fn reserve_phase(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, phase: &str) -> anyhow::Result<bool> {
    let b = desk.board.get(&ctx.id);
    let t = b.task(id).cloned().ok_or_else(|| anyhow!("Задачи {id} нет на доске"))?;
    let busy = t.phase_status.as_deref() == Some("working");
    let full = !busy && working(&b) >= super::super::schedule::SchedConfig::limit(desk, &ctx.id);
    // Пересечение файлов с идущей задачей — ждать её слияния (`schedule.rs`).
    let gate = if b.deps_done(&t) && !full { super::super::schedule::check(desk, &ctx.id, &b, &t, phase) } else { super::super::schedule::Gate::Go };
    if !b.deps_done(&t) || full || matches!(gate, super::super::schedule::Gate::Hold(_)) {
        desk.board.update_task(&ctx.id, id, |t| {
            t.pending_phase = Some(phase.into());
            t.phase_status = Some("queued".into());
            t.phase_at = Some(store::now());
        })?;
        super::super::schedule::on_queued(desk, &ctx.id, &t, phase, &gate);
        let why = match &gate {
            super::super::schedule::Gate::Hold(r) => r.clone(),
            _ if b.deps_done(&t) => "свободного места".into(),
            _ => "зависимостей".into(),
        };
        desk.board.log(&ctx.id, id, "queue", &format!("{phase}: ждёт {}", why.trim_start_matches("ждёт ")));
        return Ok(false);
    }
    desk.board.update_task(&ctx.id, id, |t| {
        t.pending_phase = None;
        t.phase_status = Some("working".into());
        t.phase_at = Some(store::now());
        t.blocked_reason = None;
        super::super::schedule::on_reserved(t, phase);
    })?;
    Ok(true)
}

/// Сессия задачи: живая или новая (продолжение). Замок — свой у задачи, не у проекта.
pub async fn ensure_task_session(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str) -> anyhow::Result<crate::claude_api::SessionState> {
    let _g = desk.board.lock_for(&format!("{}#task#{id}", ctx.id)).await;
    let t = desk.board.task(&ctx.id, id)?;
    match alive(desk, t.session_id.as_deref()) {
        Some(s) => Ok(s),
        None => session::start_task_session(desk, ctx, &t).await,
    }
}

/// Запустить занятую фазу: сессия и сообщение фазы. Ошибка — задача `failed`.
///
/// Запуск идёт отдельной задачей tokio: подготовка worktree (прогрев, при нехватке места — замер
/// диска) бывает дольше минуты, и обрыв запроса (MCP куратора, кнопка) не должен бросать задачу
/// в фазе «working» без сессии. Вызывающий по-прежнему ждёт итог, пока его не оборвали.
pub(super) async fn launch_phase(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, phase: &str, extra: Option<&str>) -> anyhow::Result<()> {
    let (desk, ctx, id, phase, extra) = (desk.clone(), ctx.clone(), id.to_string(), phase.to_string(), extra.map(str::to_string));
    tokio::spawn(async move { launch_phase_now(&desk, &ctx, &id, &phase, extra.as_deref()).await })
        .await
        .map_err(|e| anyhow::anyhow!("запуск фазы прерван: {e}"))?
}

async fn launch_phase_now(desk: &Arc<Desk>, ctx: &ProjectCtx, id: &str, phase: &str, extra: Option<&str>) -> anyhow::Result<()> {
    let r = async {
        // Первое сообщение нового разговора несёт картинки задачи блоками image (пути — в промпте).
        let first = desk.board.task(&ctx.id, id).ok().filter(|t| t.sdk_session_id.is_none()).map(|t| t.attachments).unwrap_or_default();
        let sid = ensure_task_session(desk, ctx, id).await?.id;
        // Граница фазы — безопасная точка: сжать с учётом плана или начать новую часть разговора.
        let sid = super::super::context::before_phase(desk, &sid).await;
        // Модель фазы из настроек проекта (`phaseModels`; по умолчанию не меняется).
        let sid = super::super::phase_model::apply(desk, &ctx.id, id, &sid, phase).await;
        // Уровень рассуждения задачи сменили — перезапуск с `--resume` на новом.
        let sid = super::super::session::effort::apply_task(desk, &ctx.id, id, &sid).await;
        let status = desk.board.task(&ctx.id, id).map(|t| t.status).unwrap_or_default();
        // Текст фазы по классу текущей модели сессии (`prompt_tier.rs`).
        let cfg = desk.config();
        let model = desk.claude().session(&sid).and_then(|s| s.model);
        let tier = super::super::prompt_tier::for_model(desk, &ctx.id, model.as_deref());
        let prompts = match tier {
            super::super::prompt_tier::Tier::Short => &cfg.board.short_prompts,
            super::super::prompt_tier::Tier::Detailed => &cfg.board.prompts,
        };
        // Метка панели: после перечитывания транскрипта лента видит в нём сообщение панели, не владельца.
        let mut text = if phase == RESTART_PHASE || phase == RECOVER_PHASE {
            restart_text(phase, &status, prompts.for_phase(&status))
        } else {
            prompts.for_phase(phase).to_string()
        };
        text = format!("{} {text}", crate::claude_api::PANEL_MARK);
        // Проверки проекта из его CLAUDE.md — до вердикта «готово»: в Review, а у модели без хода
        // Review (`transitions::skips_review`) — в Running и при возврате в работу.
        let restart = phase == RESTART_PHASE || phase == RECOVER_PHASE;
        let verdict_phase = super::transitions::skips_review(tier) && (matches!(phase, "running" | "resume") || (restart && status == "running"));
        if verdict_phase || phase == "review" || (restart && status == "review") {
            let repo = desk.board.task(&ctx.id, id).ok().and_then(|t| t.repo).or_else(|| ctx.default_repo().map(|r| r.1.clone()));
            let checks = repo.map(|r| super::super::prompts::project_checks(Path::new(&r))).unwrap_or_default();
            if !checks.is_empty() {
                text = format!("{text}\n\nProject checks (from CLAUDE.md) — run them before the verdict:\n- {}", checks.join("\n- "));
            }
        }
        // Критерии готовности: Planning уточняет их в плане, Review сверяется с ними (`quality/`).
        let effective = if phase == RESTART_PHASE || phase == RECOVER_PHASE { status.as_str() } else { phase };
        // Размер (до критериев готовности: они — последним абзацем) на Planning и остаток бюджета — в сообщение фазы, не в системный промпт (кэш).
        if let Some(n) = super::super::budget::phase_note(desk, &ctx.id, id, effective) {
            text = format!("{text}\n\n{n}");
        }
        if let Some(n) = crate::ext::phase_note(desk, &ctx.id, id, effective).await {
            text = format!("{text}\n\n{n}");
        }
        // Очередь (`schedule.rs`): touches на Planning, «план на ходу» у S без Planning.
        if let Some(n) = desk.board.task(&ctx.id, id).ok().and_then(|t| super::super::schedule::phase_note(&t, effective)) {
            text = format!("{text}\n\n{n}");
        }
        // Чек-листы «важных» скиллов (`skill_inject.rs`) — в сообщение фазы, не в системный промпт.
        if let Some(n) = super::super::skill_inject::phase_note(desk, &ctx.id, id, effective, &sid) {
            text = format!("{text}\n\n{n}");
        }
        // Правила коммитов репозитория задачи (`conventions/`) — всем моделям, Running и Review.
        if let Some(n) = super::super::conventions::phase_note(desk, ctx, id, effective) {
            text = format!("{text}\n\n{n}");
        }
        if let Some(n) = desk.board.task(&ctx.id, id).ok().and_then(|t| super::super::quality::phase_note(effective, &t)) {
            text = format!("{text}\n\n{n}");
        }
        if let Some(e) = extra.filter(|e| !e.trim().is_empty()) {
            text = format!("{text}\n\n{e}");
        }
        // Сообщения, пришедшие, пока задача ждала в очереди (`send_to_task`).
        let held = desk.board.task(&ctx.id, id).map(|t| t.held_messages).unwrap_or_default();
        if !held.is_empty() {
            text = format!("{text}\n\nMessages sent to you while the task waited in the queue:\n{}", held.join("\n\n"));
        }
        let (images, attachments) = crate::uploads::files_for_message(&desk.paths.data_dir, &first);
        // Промпт фазы — модели (по-английски); в ленте чата владелец видит короткую русскую строку.
        let display = phase_display(phase, &status, extra);
        let msg = OutgoingMessage { display_text: display, with_context: false, prompt: text, images, attachments };
        let msg = super::super::memory::prepare_for(desk, &ctx.id, &super::super::memory::Agent::Task(id.to_string()), msg);
        if phase == RESTART_PHASE {
            let _ = desk.claude().post_notice(&sid, &desk.restart.notice()).await;
        }
        desk.claude().send(&sid, msg).await.map_err(|e| anyhow!("{e}"))?;
        if !held.is_empty() {
            // Только доставленные: пришедшие за время отправки остаются до следующего запуска.
            let _ = desk.board.update_task(&ctx.id, id, |t| {
                let n = held.len().min(t.held_messages.len());
                t.held_messages.drain(..n);
            });
        }
        anyhow::Ok(())
    }
    .await;
    match &r {
        Ok(()) => desk.board.log(&ctx.id, id, "phase", phase),
        Err(e) => {
            let _ = desk.board.update_task(&ctx.id, id, |t| {
                t.pending_phase = None;
                t.phase_status = Some("failed".into());
                t.blocked_reason = Some(format!("{e:#}"));
            });
            desk.board.log(&ctx.id, id, "error", &format!("{e:#}"));
        }
    }
    r
}

/// Запустить фазы из очереди, где позволяют зависимости и `maxParallel`. Места занимаются под
/// замком проекта, сами запуски — после него.
pub async fn schedule(desk: &Arc<Desk>, pid: &str) {
    let Ok(ctx) = ctx(desk, pid) else { return };
    let mut reserved: Vec<(String, String)> = Vec::new();
    super::super::schedule::prepare(desk, pid).await;
    let pre = super::super::schedule::preplan_candidates(desk, pid).await;
    {
        let _g = desk.board.lock_for(pid).await;
        loop {
            let b = desk.board.get(pid);
            if working(&b) >= super::super::schedule::SchedConfig::limit(desk, pid) {
                break;
            }
            let Some(t) = super::super::schedule::next_startable(desk, pid, &b) else { break };
            let phase = t.pending_phase.clone().unwrap_or_default();
            match reserve_phase(desk, &ctx, &t.id, &phase) {
                Ok(true) => reserved.push((t.id.clone(), phase)),
                Ok(false) => break,
                Err(e) => {
                    let _ = desk.board.update_task(pid, &t.id, |t| {
                        t.pending_phase = None;
                        t.phase_status = Some("failed".into());
                        t.blocked_reason = Some(format!("{e:#}"));
                    });
                    break;
                }
            }
        }
        // Места Running заняты — ждущие Planning планируют в слотах предпланирования.
        reserved.extend(super::super::schedule::reserve_preplan(desk, pid, &pre).into_iter().map(|id| (id, "planning".to_string())));
    }
    for (id, phase) in reserved {
        changed(desk, pid);
        if let Err(e) = launch_phase(desk, &ctx, &id, &phase, None).await {
            session::curator_note(desk, pid, &id, &format!("не запустилась: {e:#}"), true).await;
        }
        changed(desk, pid);
    }
}

/// Следующая задача очереди: ждёт фазу, не заморожена, не из agtx, зависимости готовы; по
/// важности, ручному порядку и возрасту.
pub fn next_queued(b: &BoardFile) -> Option<&Task> {
    b.tasks.iter().filter(|t| t.pending_phase.is_some() && t.agtx.is_none() && !t.frozen && b.deps_done(t)).min_by_key(|t| BoardFile::queue_key(t))
}

/// Важность и место задачи (`before` — задача того же уровня, перед которой встать).
pub fn set_priority(desk: &Arc<Desk>, pid: &str, id: &str, level: &str, before: Option<&str>) -> anyhow::Result<Value> {
    let level = Priority::parse(level).ok_or_else(|| anyhow!("Важность: urgent, high, normal или low (срочно, высокий, обычный, низкий)"))?;
    desk.board.update(pid, |b| b.set_priority(id, level, before))??;
    desk.board.log(pid, id, "priority", &format!("{}{}", level.as_str(), before.map(|b| format!(" перед {b}")).unwrap_or_default()));
    changed(desk, pid);
    let (desk2, pid2) = (desk.clone(), pid.to_string());
    tokio::spawn(async move { schedule(&desk2, &pid2).await });
    Ok(json!({ "ok": true, "priority": level.as_str() }))
}

/// Заморозить (агент останавливается, очередь задачу не запускает) или разморозить (ждавшая
/// фаза снова в очереди).
pub async fn freeze_task(desk: &Arc<Desk>, pid: &str, id: &str, frozen: bool) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    if t.agtx.is_some() {
        bail!("Задача из agtx: ведите её на доске agtx");
    }
    if t.frozen == frozen {
        return Ok(json!({ "ok": true, "frozen": frozen }));
    }
    if frozen {
        let was_working = t.phase_status.as_deref() == Some("working");
        if let Some(s) = alive(desk, t.session_id.as_deref()) {
            let _ = desk.claude().interrupt(&s.id).await;
            if let Some(h) = desk.board.watchers.lock().unwrap().remove(&s.id) {
                h.abort();
            }
            desk.claude().close_session(&s.id).await;
        }
        desk.board.update_task(pid, id, |t| {
            t.frozen = true;
            // Прерванный ход продолжится после разморозки.
            if was_working && t.pending_phase.is_none() {
                t.pending_phase = Some("resume".into());
            }
            if t.status != "backlog" && t.status != "done" {
                t.phase_status = Some("exited".into());
            }
            t.blocked_reason = None;
        })?;
        desk.board.log(pid, id, "freeze", "заморожена");
    } else {
        desk.board.update_task(pid, id, |t| {
            t.frozen = false;
            t.curator = false;
            if t.pending_phase.is_some() {
                t.phase_status = Some("queued".into());
                t.phase_at = Some(store::now());
            }
        })?;
        desk.board.log(pid, id, "freeze", "разморожена");
    }
    changed(desk, pid);
    let (desk2, pid2) = (desk.clone(), pid.to_string());
    tokio::spawn(async move { schedule(&desk2, &pid2).await });
    Ok(json!({ "ok": true, "frozen": frozen }))
}

/// Куратор берёт задачу на себя («делает куратор»): заморозка с меткой, агент остановлен, очередь
/// её не запускает. `take: false` — вернуть агенту (как разморозка).
pub async fn take_task(desk: &Arc<Desk>, pid: &str, id: &str, take: bool) -> anyhow::Result<Value> {
    if !take {
        freeze_task(desk, pid, id, false).await?;
        return Ok(json!({ "ok": true, "curator": false }));
    }
    if desk.board.task(pid, id)?.status == "done" {
        bail!("Задача уже в Done");
    }
    freeze_task(desk, pid, id, true).await?;
    desk.board.update_task(pid, id, |t| t.curator = true)?;
    desk.board.log(pid, id, "freeze", "делает куратор");
    changed(desk, pid);
    Ok(json!({ "ok": true, "curator": true }))
}

/// Фаза «продолжить этап после перезапуска панели»: колонка задачи не меняется.
pub const RESTART_PHASE: &str = "restart";

/// Фаза «продолжить этап после сбоя сессии агента» (один раз, `session::exited`).
pub const RECOVER_PHASE: &str = "recover";

/// Начало причины у задачи, чей ход прервал перезапуск панели.
pub const RESTART_REASON: &str = "панель перезапущена — ход прерван";
/// То же, когда агент ждал разрешения (начинается с [`RESTART_REASON`]: продолжение то же).
pub const RESTART_PERMIT_REASON: &str = "панель перезапущена — ход прерван на запросе разрешения";

/// Сообщение агенту после перезапуска: продолжать этап с того места и напоминание этапа.
pub fn restart_text(phase: &str, status: &str, phase_prompt: &str) -> String {
    let stage = match status {
        "planning" => "Planning",
        "review" => "Review",
        _ => "Running",
    };
    let head = if phase == RECOVER_PHASE { "The agent session crashed and the panel brought it back" } else { "The panel restarted" };
    format!("{head} — continue stage {stage} from where you stopped: do not repeat what is done, check the worktree state and finish the stage.\n\nStage reminder: {phase_prompt}")
}

/// Строка сообщения фазы в ленте чата агента (сам промпт фазы — модели).
fn phase_display(phase: &str, status: &str, extra: Option<&str>) -> String {
    let stage = |s: &str| match s {
        "planning" => "Planning",
        "review" => "Review",
        "resume" => "Running (возврат в работу)",
        _ => "Running",
    };
    let head = match phase {
        RESTART_PHASE => format!("▶ Панель перезапущена — продолжаю этап {}", stage(status)),
        RECOVER_PHASE => format!("▶ Сессия поднята после сбоя — продолжаю этап {}", stage(status)),
        p => format!("▶ Фаза {}", stage(p)),
    };
    match extra.map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => format!("{head}\n\n{e}"),
        None => head,
    }
}

/// Агент задачи после перезапуска панели: тот же разговор (`--resume`), сообщение «продолжай этап»
/// с планом. Место — по `maxParallel` и зависимостям (иначе в очередь с той же фазой).
/// `Ok(true)` — запущен, `Ok(false)` — ждёт в очереди или продолжать нечего.
pub async fn resume_after_restart(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<bool> {
    continue_phase(desk, pid, id, RESTART_PHASE, "панель перезапущена — продолжаю этап сам").await
}

/// Продолжить этап задачи той же сессией (`restart` после перезапуска панели, `recover` после сбоя).
pub async fn continue_phase(desk: &Arc<Desk>, pid: &str, id: &str, phase: &str, why: &str) -> anyhow::Result<bool> {
    let ctx = ctx(desk, pid)?;
    let reserved = {
        let _g = desk.board.lock_for(pid).await;
        let t = desk.board.task(pid, id)?;
        if t.frozen || t.agtx.is_some() || !matches!(t.status.as_str(), "planning" | "running" | "review") || t.session_id.as_deref().and_then(|s| alive(desk, Some(s))).is_some() {
            return Ok(false);
        }
        desk.board.log(pid, id, phase, why);
        reserve_phase(desk, &ctx, id, phase)?
    };
    changed(desk, pid);
    if reserved {
        launch_phase(desk, &ctx, id, phase, None).await?;
        changed(desk, pid);
    }
    Ok(reserved)
}

/// После перезапуска панели: сессий задач больше нет — ходы прерваны, задачи ждут продолжения.
pub fn recover(desk: &Desk) {
    for pid in desk.config().project_ids() {
        if !desk.board.stored(&pid) {
            continue;
        }
        let _ = desk.board.update(&pid, |b| {
            b.curator.session_id = None;
            for t in &mut b.tasks {
                t.session_id = None;
                // Ворота шли: хвосты убрать, прогнать заново (`gate_resume.rs`).
                if super::super::gate_resume::on_restart(t) {
                    continue;
                }
                if matches!(t.phase_status.as_deref(), Some("working" | super::super::quality::CHECKING)) {
                    t.phase_status = Some("exited".into());
                    t.blocked_reason = Some(format!("{RESTART_REASON}; «Вернуть в работу» или сообщение продолжат"));
                    continue;
                }
                // Ждал разрешения: процесс CLI с запросом умер, ответить некуда. Ход прерван — продолжение
                // (`resume.rs`) поднимет разговор, и агент спросит снова.
                let what = t.blocked_reason.as_deref().filter(|_| t.phase_status.as_deref() == Some("blocked")).and_then(super::super::permits::waiting_permit).map(String::from);
                if let Some(what) = what.filter(|_| matches!(t.status.as_str(), "planning" | "running" | "review")) {
                    t.phase_status = Some("exited".into());
                    t.blocked_reason = Some(format!("{RESTART_PERMIT_REASON} ({}); «Вернуть в работу» или сообщение продолжат, агент спросит снова", store::clip(&what, 200)));
                    t.updated_at = store::now();
                }
            }
        });
    }
}
