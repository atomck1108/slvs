//! Ответы API и уведомление об остановке.

use chrono::Local;
use serde::{Deserialize, Serialize};

use super::state::Pending;
use super::window::{parse_time, Hit};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub label: String,
    /// `ok`, `stopped` (выключена в CLIProxy), `gate` (CLIProxy не дал выключить — стоят только чаты),
    /// `owner_disabled`, `snoozed`.
    pub state: String,
    pub top: Option<Hit>,
    pub resume_at: Option<String>,
    pub snooze_until: Option<String>,
    pub proxy_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StopStatus {
    pub enabled: bool,
    pub stop_at: u32,
    pub stopped: bool,
    /// Когда Claude снова доступен (ближайший сброс).
    pub until: Option<String>,
    pub since: Option<String>,
    pub fallback_model: Option<String>,
    pub auto_resume: bool,
    pub accounts: Vec<AccountView>,
    pub queue: Vec<Pending>,
    pub resuming: bool,
}

/// Ответ на сообщение, которое не ушло из-за остановки.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Blocked {
    pub error: String,
    pub claude_stop: bool,
    pub queued: bool,
    pub until: Option<String>,
}

pub(super) fn hhmm(t: Option<&str>) -> String {
    parse_time(t).map(|t| t.with_timezone(&Local).format("%H:%M").to_string()).unwrap_or_else(|| "сброса".into())
}

/// Уведомление об остановке или сбросе (`claude-stop` в `/api/events`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StopNotice {
    pub title: String,
    pub body: String,
}
