//! Состояние остановки: остановленные учётки, отсрочки, очередь продолжения (`claude-stop.json`).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::window::{iso, Hit};
use crate::claude_api::{ChatAttachment, InlineImage, OutgoingMessage, PermissionMode, SessionState};

/// Учётка, которую остановила панель.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedAccount {
    pub label: String,
    pub stopped_at: String,
    pub hits: Vec<Hit>,
    pub resume_at: String,
    /// Выключена в CLIProxy. `false` — CLIProxy не дал выключить: стоят только чаты панели.
    pub in_proxy: bool,
    #[serde(default)]
    pub proxy_error: Option<String>,
    /// Разовое «Всё равно отправить»: учётка включена на один ход этой сессии.
    #[serde(default)]
    pub override_session: Option<String>,
    #[serde(default)]
    pub override_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnoozeKind {
    /// «Не останавливать до сброса».
    UntilReset,
    /// «Возобновить сейчас»: до новых цифр от CLIProxy.
    ResumedNow,
    /// Владелец включил учётку в CLIProxy сам.
    OwnerEnabled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snooze {
    pub kind: SnoozeKind,
    pub since: String,
    pub until: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    /// Ход прерван остановкой: после сброса — «продолжай».
    Interrupted,
    /// Сообщение отправлено во время остановки: после сброса уходит оно.
    Blocked,
}

/// Сообщение в очереди (то, что сервер уже собрал для Claude; вложения лежат в uploads).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub display_text: String,
    pub with_context: bool,
    pub prompt: String,
    #[serde(default)]
    pub images: Vec<InlineImage>,
    #[serde(default)]
    pub attachments: Vec<ChatAttachment>,
}

impl From<OutgoingMessage> for QueuedMessage {
    fn from(m: OutgoingMessage) -> Self {
        QueuedMessage { display_text: m.display_text, with_context: m.with_context, prompt: m.prompt, images: m.images, attachments: m.attachments }
    }
}

impl From<QueuedMessage> for OutgoingMessage {
    fn from(m: QueuedMessage) -> Self {
        OutgoingMessage { display_text: m.display_text, with_context: m.with_context, prompt: m.prompt, images: m.images, attachments: m.attachments }
    }
}

/// Чат, который продолжится после сброса.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub session_id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub task_key: Option<String>,
    pub title: String,
    pub model: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    pub cwd: String,
    pub kind: PendingKind,
    #[serde(default)]
    pub message: Option<QueuedMessage>,
    pub at: String,
}

impl Pending {
    pub fn from_session(s: &SessionState, kind: PendingKind, message: Option<QueuedMessage>, now: DateTime<Utc>) -> Pending {
        Pending {
            session_id: s.id.clone(),
            sdk_session_id: s.sdk_session_id.clone(),
            project_id: s.project_id.clone(),
            task_key: s.task_key.clone(),
            title: s.title.clone(),
            model: s.model.clone(),
            permission_mode: s.permission_mode,
            cwd: s.cwd.clone(),
            kind,
            message,
            at: iso(now),
        }
    }
    pub(super) fn matches(&self, id: &str, sdk: Option<&str>) -> bool {
        self.session_id == id || (sdk.is_some() && self.sdk_session_id.as_deref() == sdk)
    }
}

impl StopState {
    /// Ближайший сброс среди остановленных учёток.
    pub(super) fn earliest_resume(&self) -> Option<String> {
        self.accounts.values().map(|a| a.resume_at.clone()).min()
    }
}

/// `DATA_DIR/claude-stop.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopState {
    #[serde(default)]
    pub accounts: BTreeMap<String, StoppedAccount>,
    #[serde(default)]
    pub snoozes: BTreeMap<String, Snooze>,
    #[serde(default)]
    pub queue: Vec<Pending>,
    /// Claude остановлен целиком с этого времени (`None` — работает).
    #[serde(default)]
    pub stopped_since: Option<String>,
}
