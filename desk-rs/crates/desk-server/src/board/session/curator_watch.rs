//! Наблюдатель ленты куратора: id разговора, итоги ходов, перезапуск без MCP доски.

use crate::claude_api::{ChatItem, SessionEvent, SessionState, SessionStatus};
use crate::Desk;

use std::sync::Arc;

use super::restart_curator;

/// Запомнить id CLI куратора, как только он появится (для продолжения после перезапуска).
pub(super) fn watch_curator(desk: &Arc<Desk>, pid: &str, sid: &str) {
    let Ok(mut rx) = desk.claude().subscribe(sid) else { return };
    let (desk, pid, sid) = (desk.clone(), pid.to_string(), sid.to_string());
    tokio::spawn(async move {
        let agent = super::super::memory::Agent::Curator;
        let mut compactions: Option<u32> = None;
        let mut tools = 0usize;
        let mut last_text = String::new();
        let mut auto_turn = false;
        // Ход начат сообщением владельца из Telegram: итог — реплаем на него.
        let mut telegram: Option<i64> = None;
        // Компаньон: готовые ответы (один раз на пункт) и оценки симпатии за ход.
        let mut replied: std::collections::HashSet<String> = Default::default();
        let mut affection: Vec<i32> = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let SessionEvent::Item { item } = &ev {
                match item {
                    ChatItem::Tool { .. } => tools += 1,
                    ChatItem::Assistant { id, text, streaming, parent_id: None, .. } if !text.trim().is_empty() => {
                        last_text = text.clone();
                        if !*streaming && replied.insert(id.clone()) {
                            affection.extend(crate::companion::on_reply(&desk, text));
                        }
                    }
                    ChatItem::User { text, queued, .. } => {
                        auto_turn = text.starts_with("▶ продолжаю по плану");
                        // В очереди — ещё не у модели: узнаём, когда дойдёт (`queued` снят).
                        if *queued != Some(true) {
                            if let Some(m) = desk.telegram.take_turn(&pid, text) {
                                telegram = Some(m);
                            }
                        }
                    }
                    ChatItem::Result { is_error, .. } => {
                        crate::companion::on_turn_end(&desk, &std::mem::take(&mut affection));
                        if replied.len() > 500 {
                            replied.clear();
                        }
                        let is_error = *is_error;
                        let st = desk.claude().session(&sid);
                        super::super::memory::on_turn_end(&desk, &pid, &agent, is_error, st.as_ref());
                        let mut busy = false;
                        if let Some(st) = st.as_ref().filter(|_| !is_error) {
                            busy = super::super::context::on_turn_end(&desk, &agent, st).await;
                        }
                        if !busy {
                            let tokens = st.as_ref().and_then(|s| s.context_tokens).unwrap_or(0);
                            super::super::autopilot::on_turn_end(&desk, &pid, &last_text, tools, tokens, auto_turn);
                        }
                        if let Some(m) = telegram.take() {
                            let (desk, pid, text) = (desk.clone(), pid.clone(), last_text.clone());
                            tokio::spawn(async move { desk.telegram.reply_turn(&desk, &pid, m, &text, is_error).await });
                        }
                        tools = 0;
                        last_text.clear();
                    }
                    _ => {}
                }
            }
            if let SessionEvent::Snapshot { state, .. } | SessionEvent::State { state } = &ev {
                // Сжатие контекста CLI — разрыв: следующий ход с передачей дел.
                if compactions.is_some_and(|c| state.compactions > c) {
                    super::super::memory::mark_handoff(&desk, &pid, &agent, "контекст сжат (Claude Code пересказал разговор)");
                }
                compactions = Some(state.compactions);
                if let Some(sdk) = &state.sdk_session_id {
                    let _ = desk.board.update(&pid, |b| {
                        if b.curator.session_id.as_deref() == Some(sid.as_str()) && b.curator.sdk_session_id.as_deref() != Some(sdk) {
                            b.curator.sdk_session_id = Some(sdk.clone());
                        }
                    });
                }
                if matches!(state.status, SessionStatus::Closed | SessionStatus::Error) {
                    break;
                }
                // Инструменты доски пропали — между ходами перезапуск с тем же разговором (один раз).
                if state.status == SessionStatus::Idle && lacks_board_mcp(state)
                    && desk.board.get(&pid).curator.session_id.as_deref() == Some(sid.as_str())
                    && may_restart_for_mcp(&format!("{pid}#curator"))
                {
                    let (desk, pid) = (desk.clone(), pid.clone());
                    tokio::spawn(async move {
                        if let Err(e) = restart_curator(&desk, &pid, "MCP доски не подключён").await {
                            tracing::warn!("доска {pid}: куратор не перезапущен: {e:#}");
                        }
                    });
                    break;
                }
            }
        }
    });
}

/// Сессия доски без MCP доски: CLI доложил серверы MCP (после init), а `slvs` среди них нет или
/// он не подключился (токен потерян после перезапуска, сессию подняли не тем путём).
/// Перезапуск из-за пропавшего MCP — не чаще раза в 10 минут на сессию доски (иначе, если сервер
/// MCP не поднимается совсем, перезапуски шли бы по кругу).
pub fn may_restart_for_mcp(key: &str) -> bool {
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::OnceLock::new();
    let mut m = LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    if m.get(key).is_some_and(|t| now.duration_since(*t) < std::time::Duration::from_secs(600)) {
        return false;
    }
    m.insert(key.to_string(), now);
    true
}

pub fn lacks_board_mcp(state: &SessionState) -> bool {
    !state.mcp.is_empty() && !state.mcp.iter().any(|m| m.name == "slvs" && m.status == "connected")
}

