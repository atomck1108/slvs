//! Агент задачи: сообщения, его ответы, выбор модели и маршрутизатор.

use super::*;

/// Сообщение агенту задачи (между ходами: идущий ход не прерывается, сообщение ждёт в очереди
/// сессии). Закрытая сессия поднимается с `--resume`. Файлы копируются агенту.
pub async fn send_to_task(desk: &Arc<Desk>, pid: &str, id: &str, text: &str, files: &[String], from: &str) -> anyhow::Result<Value> {
    let ctx = ctx(desk, pid)?;
    let t = desk.board.task(pid, id)?;
    if t.agtx.is_some() {
        bail!("Задача из agtx: пишите агенту на доске agtx");
    }
    let copied = copy_files(desk, &ctx, files, &task_files_dir(desk, pid, id))?;
    let body = crate::uploads::with_attachments_block(text.trim(), &copied);
    // Картинки агент получает блоками image (не только путями), в ленте — превью у пузыря.
    let (images, attachments) = crate::uploads::files_for_message(&desk.paths.data_dir, &copied);
    // Агент ждёт ответа куратора в ask_curator: ответ уходит прямо в вызов инструмента.
    if from == "curator" {
        if let Some(tx) = desk.board.asks.lock().unwrap().remove(&(pid.to_string(), id.to_string())) {
            if tx.send((body.clone(), images.clone())).is_ok() {
                desk.board.log(pid, id, "send", &format!("куратор (ответ на вопрос): {body}"));
                return Ok(json!({ "ok": true, "delivered": "answer" }));
            }
        }
    }
    if from == "owner" {
        super::super::decisions::settle_elsewhere(desk, &format!("task:{pid}:{id}"), &body);
    }
    let prompt = match from {
        "curator" => format!("[куратор] {body}"),
        "owner" => body.clone(),
        // Итоги, которые шлёт сама панель (секретный файл…): метка панели — лента покажет служебной строкой.
        "панель" => format!("{} {body}", crate::claude_api::PANEL_MARK),
        other => format!("[{other}] {body}"),
    };
    // Задача ждёт в очереди (места, пересечения файлов, разморозки): сообщение ждёт с ней и уйдёт
    // с сообщением фазы при штатном запуске — не поднимать сессию в обход `maxParallel`.
    if t.pending_phase.is_some() && t.phase_status.as_deref() != Some("working") {
        desk.board.update_task(pid, id, |t| t.held_messages.push(prompt.clone()))?;
        desk.board.log(pid, id, "send", &format!("{from} (дойдёт при запуске из очереди): {}", store::clip(&body, 500)));
        changed(desk, pid);
        return Ok(json!({ "ok": true, "delivered": "on_start", "files": copied }));
    }
    let sid = match alive(desk, t.session_id.as_deref()) {
        Some(s) => s.id,
        None if t.status == "backlog" => bail!("Задача ещё в Backlog: сначала запустите её"),
        None => ensure_task_session(desk, &ctx, id).await?.id,
    };
    let busy = desk.claude().session(&sid).is_some_and(|s| s.turn.is_some() || s.status == crate::claude_api::SessionStatus::Running);
    let msg = OutgoingMessage { display_text: prompt.clone(), with_context: false, prompt, images, attachments };
    let msg = super::super::memory::prepare_for(desk, pid, &super::super::memory::Agent::Task(id.to_string()), msg);
    desk.claude().send(&sid, msg).await.map_err(|e| anyhow!("{e}"))?;
    desk.board.update_task(pid, id, |t| {
        if t.status != "done" {
            t.phase_status = Some("working".into());
            t.phase_at = Some(store::now());
            t.blocked_reason = None;
        }
    })?;
    desk.board.log(pid, id, "send", &format!("{from}: {}", store::clip(&body, 500)));
    changed(desk, pid);
    Ok(json!({ "ok": true, "delivered": if busy { "queued" } else { "sent" }, "files": copied }))
}

/// Последние ответы агента: итог фазы и хвост ленты. Без `full` тексты обрезаны: у ответа агента —
/// конец (выводы там), у сообщений ему (длинные сообщения фаз) — начало.
pub async fn read_output(desk: &Arc<Desk>, pid: &str, id: &str, limit: usize, full: bool) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    let mut items: Vec<Value> = Vec::new();
    if let Some(s) = alive(desk, t.session_id.as_deref()) {
        if let Ok(mut rx) = desk.claude().subscribe(&s.id) {
            if let Ok(Some(crate::claude_api::SessionEvent::Snapshot { items: list, .. })) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
                for item in list.iter().rev() {
                    use crate::claude_api::ChatItem as C;
                    let v = match item {
                        C::Assistant { text, streaming: false, parent_id: None, .. } => {
                            json!({ "kind": "assistant", "text": if full { text.clone() } else { super::super::mcp_out::clip_tail(text, 1500) } })
                        }
                        C::User { text, .. } => json!({ "kind": "user", "text": if full { text.clone() } else { store::clip(text, 300) } }),
                        C::Tool { name, status, parent_id: None, .. } => json!({ "kind": "tool", "name": name, "status": status }),
                        C::Result { is_error, .. } => json!({ "kind": "turn_end", "error": is_error }),
                        _ => continue,
                    };
                    items.push(v);
                    if items.len() >= limit {
                        break;
                    }
                }
                items.reverse();
            }
        }
    }
    Ok(json!({
        "id": t.id, "title": t.title, "status": t.status, "phaseStatus": t.phase_status, "blockedReason": t.blocked_reason,
        "lastReport": if full { t.last_report } else { t.last_report.map(|r| store::clip(&r, 1500)) }, "items": items,
    }))
}

/// Владелец выбрал задаче модель: следующий запуск агента — на ней, а не на прежней «последней».
/// На какой модели шёл разговор, остаётся известным (`sdk_model`): по ней следующий запуск решает,
/// продолжать ли его с `--resume` или начать новый (другой провайдер).
pub fn owner_picked_model(desk: &Desk, pid: &str, id: &str) {
    let Ok(t) = desk.board.task(pid, id) else { return };
    let conv = desk.last_models.for_sdk(t.sdk_session_id.as_deref());
    desk.last_models.forget_sdk(t.sdk_session_id.as_deref());
    let _ = desk.board.update_task(pid, id, |t| {
        if t.sdk_model.is_none() && t.sdk_session_id.is_some() {
            t.sdk_model = conv.clone().or(t.launched_model.clone()).filter(|m| !m.is_empty());
        }
        t.launched_model = None;
        t.failover_model = None;
        t.failover_reason = None;
        t.failover_pause = None;
        t.retry_model = None;
    });
}

/// Модель выбрана явно (`move_task`/`start_task` с `model`), а живая сессия агента — на другой
/// (запасная после failover, `retry_model`): закрыть её, чтобы запуск фазы поднял новую на
/// выбранной. Иначе `ensure_task_session` отдал бы прежний процесс с его моделью и окружением.
async fn restart_on_picked(desk: &Arc<Desk>, pid: &str, id: &str) {
    let Ok(t) = desk.board.task(pid, id) else { return };
    let Some(s) = alive(desk, t.session_id.as_deref()) else { return };
    let target = session::own_model(desk, pid, id, desk.claude_stop.stopped_until().await.is_some());
    if s.model.as_deref() == Some(target.as_str()) {
        return;
    }
    let _g = desk.board.lock_for(&format!("{pid}#task#{id}")).await;
    super::super::quality::close_agent(desk, &t).await;
    let _ = desk.board.update_task(pid, id, |t| t.session_id = None);
    desk.board.log(pid, id, "session", &format!("выбрана модель {target}: сессия {} на {} закрыта, агент продолжит в новой", s.id, s.model.as_deref().unwrap_or("модели по умолчанию")));
}

/// Модель перед запуском: своя из диалога и свежее решение маршрутизатора для «Авто».
pub async fn prepare_start(desk: &Arc<Desk>, pid: &str, id: &str, model: Option<&str>) -> anyhow::Result<Option<Decision>> {
    use crate::task_models::{choice, AUTO};
    if let Some(m) = model {
        desk.task_models.set_task(pid, id, Some(m).filter(|m| !m.is_empty()))?;
        owner_picked_model(desk, pid, id);
        restart_on_picked(desk, pid, id).await;
    }
    let router_on = desk.config().router.enabled;
    let p = desk.task_models.project(pid);
    if !router_on || choice(&p, Some(id), router_on).0.as_deref() != Some(AUTO) {
        return Ok(None);
    }
    let t = desk.board.task(pid, id)?;
    let stopped = desk.claude_stop.stopped_until().await.is_some();
    let started = t.launched_model.is_some();
    let at = to_agtx(&desk.board.get(pid), &t);
    let stale_stop = p.routed.get(id).is_some_and(|d| d.claude_stopped != stopped);
    if if started { !stale_stop } else { !crate::model_router::needs_route(&p, &at, router_on, stopped, false) } {
        return Ok(p.routed.get(id).cloned());
    }
    let ctx = ctx(desk, pid)?;
    let rctx = crate::model_router::gather(desk).await;
    crate::model_router::route_task(desk, &ctx.work, &at, &rctx).await.map(Some)
}

/// Маршрутизатор по новым и изменённым задачам с «Авто», пока их агенты не запускались.
pub async fn sweep(desk: Arc<Desk>, pid: String) {
    if !desk.config().router.enabled {
        return;
    }
    let Ok(ctx) = ctx(&desk, &pid) else { return };
    let b = desk.board.get(&pid);
    let stopped = desk.claude_stop.stopped_until().await.is_some();
    let mut rctx = None;
    for t in &b.tasks {
        let p = desk.task_models.project(&pid);
        let at = to_agtx(&b, t);
        if !crate::model_router::needs_route(&p, &at, true, stopped, t.launched_model.is_some()) {
            continue;
        }
        if rctx.is_none() {
            rctx = Some(crate::model_router::gather(&desk).await);
        }
        if let Err(e) = crate::model_router::route_task(&desk, &ctx.work, &at, rctx.as_ref().unwrap()).await {
            tracing::warn!("router {}: {e:#}", t.id);
        }
        changed(&desk, &pid);
    }
}

/// Владелец написал агенту задачи сам: короткая заметка куратору (не будит).
pub async fn mirror_owner(desk: &Arc<Desk>, pid: &str, id: &str, text: &str) {
    if desk.board.get(pid).task(id).is_none() {
        return;
    }
    desk.board.log(pid, id, "owner", text);
    session::curator_note(desk, pid, id, &format!("владелец написал агенту: {}", store::clip(text, 300)), false).await;
}
