//! Прогресс задачи своей доски по ленте её сессии: те же шкалы, что у agtx (`task_progress.rs`),
//! только события берутся из сессии панели, а не из транскрипта на диске.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use crate::task_progress::{compute, AgentView, LastTurn, SelfEstimate, TaskProgress, TaskSnap, TranscriptState};
use crate::claude_api::{ChatItem, ToolStatus};

use super::store::Task;

/// Разбор ленты одной сессии.
#[derive(Debug, Default)]
pub struct Track {
    state: TranscriptState,
    seen_tools: HashSet<String>,
    done_tools: HashSet<String>,
    seen_text: HashSet<String>,
    seen_results: HashSet<String>,
    /// Текст последнего ответа модели.
    pub last_text: Option<String>,
}

const SELF_STALE_SECS: i64 = 20 * 60;

impl Track {
    fn line(&mut self, v: Value) {
        self.state.feed_line(&v.to_string());
    }

    /// Пункт ленты: превращается в строку транскрипта того же вида, что пишет Claude Code.
    pub fn feed(&mut self, item: &ChatItem) {
        match item {
            ChatItem::User { ts, text, .. } => {
                self.line(json!({ "type": "user", "timestamp": ts, "message": { "content": [{ "type": "text", "text": text }] } }));
            }
            ChatItem::Assistant { id, ts, text, streaming, parent_id } => {
                if *streaming || parent_id.is_some() || !self.seen_text.insert(id.clone()) {
                    return;
                }
                self.last_text = Some(text.clone());
                self.line(json!({ "type": "assistant", "timestamp": ts, "message": { "content": [{ "type": "text", "text": text }] } }));
            }
            ChatItem::Tool { id, ts, name, input, status, result, parent_id, end_ts, .. } => {
                if parent_id.is_some() {
                    return; // субагенты — не про задачу
                }
                if self.seen_tools.insert(id.clone()) {
                    self.line(json!({ "type": "assistant", "timestamp": ts, "message": { "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } }));
                }
                if *status != ToolStatus::Running && self.done_tools.insert(id.clone()) {
                    let content = result.clone().unwrap_or_default();
                    self.line(json!({ "type": "user", "timestamp": end_ts.as_ref().unwrap_or(ts), "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": content }] } }));
                }
            }
            ChatItem::Result { id, ts, .. } if self.seen_results.insert(id.clone()) => {
                self.line(json!({ "type": "assistant", "timestamp": ts, "message": { "content": [], "stop_reason": "end_turn" } }));
            }
            _ => {}
        }
    }

    /// Шкалы для карточки.
    pub fn progress(&self, t: &Task, now: DateTime<Utc>) -> TaskProgress {
        let snap = TaskSnap {
            id: t.id.clone(),
            status: t.status.clone(),
            phase_status: t.phase_status.clone(),
            agent_state: None,
            blocked_reason: t.blocked_reason.clone(),
            worktree_path: t.worktree.clone(),
            pr_number: t.pr_number,
        };
        let s = &self.state;
        let view = AgentView { todos: s.todo_list(), plan: s.plan().cloned(), last: s.last.clone(), last_at: s.last_at, marker: s.markers.last().cloned() };
        let mut p = compute(&snap, &view, now);
        if let Some(m) = s.markers.last() {
            let at = m.at.unwrap_or(now);
            let age = (now - at).num_seconds().max(0);
            let previous = s.markers.iter().rev().nth(1).map(|m| m.percent);
            p.self_estimate = Some(SelfEstimate {
                percent: m.percent,
                note: m.note.clone(),
                at: at.to_rfc3339(),
                age_secs: age,
                // Пока идёт инструмент (долгий `cargo test`), отметка не устаревает: агент работает.
                stale: t.phase_status.as_deref() == Some("working") && age > SELF_STALE_SECS && !matches!(s.last, Some(LastTurn::Tool(_))),
                lowered: previous.is_some_and(|prev| prev > m.percent),
                previous,
            });
        }
        p
    }
}

/// Прогресс задачи без ленты (сессии ещё не было или панель перезапущена).
pub fn bare(t: &Task, now: DateTime<Utc>) -> TaskProgress {
    Track::default().progress(t, now)
}
