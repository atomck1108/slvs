//! Наблюдатель ленты сессии задачи: фаза, падение сессии, подъём упавшего агента.

use std::sync::Arc;

use crate::claude_api::{ChatItem, PermissionStatus, SessionEvent, SessionStatus};
use crate::Desk;

use super::super::store;
use super::{changed, curator_note, lacks_board_mcp, may_restart_for_mcp};

/// Наблюдатель ленты сессии задачи: фаза готова, вопрос, падение → задача и заметка куратору.
pub fn watch_task(desk: &Arc<Desk>, pid: &str, task_id: &str, session_id: &str) {
    let Ok(mut rx) = desk.claude().subscribe(session_id) else { return };
    let (desk2, pid, task_id, sid) = (desk.clone(), pid.to_string(), task_id.to_string(), session_id.to_string());
    let handle = tokio::spawn(async move {
        let desk = desk2;
        let key = (pid.clone(), task_id.clone());
        let mut asked: Option<String> = None;
        let agent = super::super::memory::Agent::Task(task_id.clone());
        let mut compactions: Option<u32> = None;
        while let Some(ev) = rx.recv().await {
            let mine = desk.board.with(&pid, |b| b.task(&task_id).is_some_and(|t| t.session_id.as_deref() == Some(sid.as_str())));
            if !mine {
                break; // у задачи уже другая сессия
            }
            let items: Vec<ChatItem> = match &ev {
                SessionEvent::Snapshot { items, .. } => items.clone(),
                SessionEvent::Item { item } => vec![item.clone()],
                _ => vec![],
            };
            for item in &items {
                desk.board.tracks.lock().unwrap().entry(key.clone()).or_default().feed(item);
            }
            if let SessionEvent::Snapshot { state, .. } | SessionEvent::State { state } = &ev {
                if compactions.is_some_and(|c| state.compactions > c) {
                    super::super::memory::mark_handoff(&desk, &pid, &agent, "контекст сжат (Claude Code пересказал разговор)");
                }
                compactions = Some(state.compactions);
                if let Some(sdk) = &state.sdk_session_id {
                    // Модель сменили без перезапуска (failover, владелец в чате): разговор теперь на ней.
                    let model = state.model.clone().filter(|m| !m.is_empty());
                    let _ = desk.board.update_task(&pid, &task_id, |t| {
                        if t.sdk_session_id.as_deref() != Some(sdk) {
                            t.sdk_session_id = Some(sdk.clone());
                        }
                        if model.is_some() && t.sdk_model != model {
                            t.sdk_model = model.clone();
                        }
                    });
                }
                if state.status == SessionStatus::Idle && lacks_board_mcp(state) && may_restart_for_mcp(&format!("{pid}#{task_id}")) {
                    tracing::warn!("доска {pid}: у агента задачи {task_id} нет MCP доски — перезапуск с тем же разговором");
                    let (d, p, t, old) = (desk.clone(), pid.clone(), task_id.clone(), sid.clone());
                    tokio::spawn(async move {
                        d.claude().close_session(&old).await;
                        let _ = d.board.update_task(&p, &t, |x| x.session_id = None);
                        if let Ok(ctx) = super::super::engine::ctx(&d, &p) {
                            if let Ok(s) = super::super::engine::ensure_task_session(&d, &ctx, &t).await {
                                let _ = d.claude().post_notice(&s.id, "S.L.V.S.: агент перезапущен с тем же разговором — инструменты доски на месте.").await;
                            }
                        }
                    });
                    break;
                }
                match state.status {
                    // `/compact` панели — не фаза: статус фазы не трогается.
                    SessionStatus::Running if super::super::context::is_compacting(&sid) => {}
                    SessionStatus::Running => set_phase(&desk, &pid, &task_id, "working", None),
                    SessionStatus::Closed | SessionStatus::Error => {
                        let err = state.error.clone();
                        exited(&desk, &pid, &task_id, err.as_deref()).await;
                        break;
                    }
                    _ => {}
                }
            }
            if matches!(ev, SessionEvent::Snapshot { .. }) {
                continue; // старая лента — не события
            }
            for item in items {
                match item {
                    ChatItem::Permission { id, status: PermissionStatus::Pending, tool_name, title, .. } if asked.as_deref() != Some(&id) => {
                        asked = Some(id);
                        // С маршрутом через куратора отметку и заметку ставит `permits::on_new`.
                        if super::super::project_ctx(&desk.config(), &pid).is_some_and(|c| super::super::permits::enabled(&desk.config().board, &c)) {
                            continue;
                        }
                        let what = title.unwrap_or_else(|| format!("разрешить {tool_name}?"));
                        let why = format!("{}{what}", super::super::permits::WAIT_OWNER);
                        set_phase(&desk, &pid, &task_id, "blocked", Some(why.clone()));
                        curator_note(&desk, &pid, &task_id, &why, super::super::wake::Wake::Act).await;
                    }
                    ChatItem::Result { .. } if super::super::context::take_compacting(&sid) => {
                        // Итог `/compact` панели: не фаза (автопуть, отчёт, прогресс и защита от петли
                        // его не видят); следующее сообщение агенту — с передачей дел и планом.
                        super::super::memory::mark_handoff(&desk, &pid, &agent, "контекст сжат панелью (/compact с учётом плана)");
                        desk.board.log(&pid, &task_id, "session", "контекст сжат (/compact)");
                        changed(&desk, &pid);
                    }
                    ChatItem::Result { is_error, text, .. } => {
                        // Ответ этого хода: забираем, чтобы ход без текста не унаследовал прежний
                        // (прежний «ИТОГ: готово» в Running увёл бы задачу на ворота без нового вердикта).
                        let report = desk.board.tracks.lock().unwrap().get_mut(&key).and_then(|t| t.last_text.take());
                        let report = report.or(text).unwrap_or_default();
                        let _ = desk.board.update_task(&pid, &task_id, |t| {
                            t.last_report = Some(store::clip(&report, 4000));
                            if t.phase_status.as_deref() != Some("queued") {
                                t.phase_status = Some(if is_error { "failed".into() } else { "ready".into() });
                                t.phase_at = Some(store::now());
                                t.blocked_reason = None;
                            }
                        });
                        let st = desk.claude().session(&sid);
                        // `/compact` агенту — только в безопасной точке: перед сообщением следующей фазы
                        // (`context::before_phase`) или между ходами, когда перехода нет (ниже).
                        super::super::memory::on_turn_end(&desk, &pid, &agent, is_error, st.as_ref());
                        if !is_error && desk.board.task(&pid, &task_id).is_ok_and(|t| t.status == "planning") {
                            super::super::schedule::on_planning_report(&desk, &pid, &task_id, &report);
                            if let Some(n) = super::super::memory::derive_plan_if_missing(&desk, &pid, &agent, &report) {
                                let why = format!("план агента не записан (plan_set) — панель составила его из ответа Planning: {n} п.");
                                desk.board.log(&pid, &task_id, "plan", &why);
                                super::super::memory::notify_plan(&desk, &pid, &agent, &[why]).await;
                            }
                            super::super::budget::on_planning_report(&desk, &pid, &task_id, &report);
                        }
                        let what = if is_error { "ход закончился ошибкой" } else { "ход закончен" };
                        // Автопуть: переход дальше сам — куратору заметка без пробуждения.
                        let auto = !is_error && super::super::engine::ctx(&desk, &pid).is_ok_and(|c| super::super::engine::auto_on(&desk, &c));
                        curator_note(&desk, &pid, &task_id, &format!("{what}. Итог: {}", store::clip(&report, 700)), !auto).await;
                        changed(&desk, &pid);
                        if auto {
                            tokio::spawn(super::super::engine::auto_advance(desk.clone(), pid.clone(), task_id.clone(), report.clone()));
                        }
                        super::super::engine::schedule(&desk, &pid).await;
                        if !auto && !is_error {
                            super::super::context::agent_idle(&desk, &pid, &task_id, &sid).await;
                        }
                    }
                    _ => {}
                }
            }
        }
        desk.board.watchers.lock().unwrap().remove(&sid);
    });
    if let Some(old) = desk.board.watchers.lock().unwrap().insert(session_id.to_string(), handle.abort_handle()) {
        old.abort();
    }
}

pub(in crate::board) fn set_phase(desk: &Desk, pid: &str, id: &str, phase: &str, reason: Option<String>) {
    let changed_now = desk
        .board
        .update_task(pid, id, |t| {
            if t.phase_status.as_deref() == Some(phase) && t.blocked_reason == reason {
                return false;
            }
            t.phase_status = Some(phase.into());
            t.phase_at = Some(store::now());
            t.blocked_reason = reason;
            true
        })
        .unwrap_or(false);
    if changed_now {
        changed(desk, pid);
    }
}

async fn exited(desk: &Arc<Desk>, pid: &str, id: &str, error: Option<&str>) {
    // Панель закрывается: ход прерывает она сама — после запуска его продолжит `resume.rs`.
    if desk.restart.shutting_down() {
        return;
    }
    let Ok(t) = desk.board.task(pid, id) else { return };
    if t.status == "done" || t.status == "backlog" {
        return;
    }
    set_phase(desk, pid, id, "exited", error.map(String::from));
    curator_note(desk, pid, id, &format!("сессия агента закрылась{}", error.map(|e| format!(": {e}")).unwrap_or_default()), true).await;
    // Процесс агента упал посреди этапа (не заморозка и не остановка владельцем) — поднять его
    // самим один раз за полчаса, без «Вернуть в работу».
    if error.is_some() && !t.frozen && t.agtx.is_none() && matches!(t.status.as_str(), "planning" | "running" | "review") && may_recover(desk, pid, id) {
        let (d, p, i) = (desk.clone(), pid.to_string(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(RECOVER_DELAY).await;
            let still = d.board.task(&p, &i).is_ok_and(|t| t.phase_status.as_deref() == Some("exited") && !t.frozen && t.pending_phase.is_none());
            if still {
                if let Err(e) = super::super::engine::continue_phase(&d, &p, &i, super::super::engine::RECOVER_PHASE, "сессия агента упала — поднимаю сам (один раз)").await {
                    tracing::warn!("доска {p}: задача {i} не поднялась после сбоя: {e:#}");
                }
            }
        });
    }
    super::super::engine::schedule(desk, pid).await;
}

/// Пауза перед подъёмом упавшего агента (`cfg(test)` — короткая).
const RECOVER_DELAY: std::time::Duration = if cfg!(test) { std::time::Duration::from_millis(50) } else { std::time::Duration::from_secs(20) };

/// Подъём упавшего агента — не чаще раза в 30 минут на задачу.
fn may_recover(desk: &Desk, pid: &str, id: &str) -> bool {
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::OnceLock::new();
    let key = format!("{}#{pid}#{id}", desk.paths.data_dir.display());
    let mut m = LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    if m.get(&key).is_some_and(|t| now.duration_since(*t) < std::time::Duration::from_secs(1800)) {
        return false;
    }
    m.insert(key, now);
    true
}

