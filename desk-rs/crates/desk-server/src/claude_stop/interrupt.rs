//! Прерывание хода на границе инструмента.

use std::collections::HashSet;
use std::time::Duration;

use crate::claude_api::{ChatItem, SessionEvent, SessionStatus, SharedBackend, ToolStatus};

/// Прервать ход на границе инструмента: идущий инструмент доделывается, ход прерывается до ответа
/// модели. Ждёт не дольше `limit`. `false` — ход закончился сам без ошибки (прерывать было нечего).
pub async fn interrupt_at_boundary(backend: SharedBackend, id: &str, limit: Duration) -> bool {
    let Ok(mut rx) = backend.subscribe(id) else { return false };
    let mut tools: HashSet<String> = HashSet::new();
    match rx.recv().await {
        Some(SessionEvent::Snapshot { state, items, .. }) => {
            if !matches!(state.status, SessionStatus::Running | SessionStatus::Waiting) {
                return false;
            }
            if state.status == SessionStatus::Running {
                for item in items {
                    // Фоновый субагент идёт и после конца хода — границы не ждём.
                    if let ChatItem::Tool { id, status: ToolStatus::Running, subagent, .. } = item {
                        if !subagent.is_some_and(|s| s.background) {
                            tools.insert(id);
                        }
                    }
                }
            }
        }
        _ => return false,
    }
    let deadline = tokio::time::Instant::now() + limit;
    while !tools.is_empty() {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Err(_) => break,
            Ok(None) => return false,
            Ok(Some(SessionEvent::Item { item: ChatItem::Tool { id, status, subagent, .. } })) => {
                if status == ToolStatus::Running && !subagent.is_some_and(|s| s.background) {
                    tools.insert(id);
                } else {
                    tools.remove(&id);
                }
            }
            Ok(Some(SessionEvent::Item { item: ChatItem::Result { is_error, .. } })) => return is_error,
            Ok(Some(SessionEvent::State { state })) if state.status == SessionStatus::Waiting => break,
            Ok(Some(SessionEvent::State { state })) if !matches!(state.status, SessionStatus::Running) => return false,
            _ => {}
        }
    }
    backend.interrupt(id).await.is_ok()
}
