//! Остановка Claude на пороге лимита подписки (по умолчанию 95 %) и продолжение после сброса.
//!
//! Цифры — те же, что на странице «Лимиты»: CLIProxy запоминает заголовки
//! `anthropic-ratelimit-unified-*` последнего ответа каждой учётки и отдаёт их в
//! `GET /v0/management/auth-files` (`quota.signals`, по моделям — `model_quotas`).
//!
//! * Учётка Claude, у которой любое окно (5 ч, неделя, неделя по модели) дошло до порога,
//!   выключается в CLIProxy: `PATCH /v0/management/auth-files/status {"name": <id>, "disabled": true}`.
//!   Так стоят и чаты S.L.V.S., и агенты доски agtx — все ходят в Claude через CLIProxy.
//! * Запись об этом лежит в `DATA_DIR/claude-stop.json`: после сброса окна (время из заголовка
//!   `…-Reset`) учётка включается обратно. Учётку, которую выключил сам владелец, панель не трогает.
//! * Когда остановлены все учётки Claude, чаты с моделью Claude не начинают новых ходов: идущий ход
//!   прерывается на границе инструмента (когда инструмент закончил, а модель ещё не ответила),
//!   а сообщение, отправленное во время остановки, ставится в очередь. После сброса чаты
//!   продолжаются сами, по одному, с паузой; агентам agtx, которые встали, уходит то же «продолжай».


use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::{Mutex, Notify};

mod actions;
mod check;
mod config;
mod env;
mod interrupt;
mod proxy;
mod resume;
mod state;
mod views;
mod window;

pub use config::StopConfig;
pub use env::StopEnv;
pub use interrupt::interrupt_at_boundary;
pub use proxy::{HttpProxy, Proxy};
pub use state::{Pending, PendingKind, QueuedMessage, Snooze, SnoozeKind, StopState, StoppedAccount};
pub use views::{AccountView, Blocked, StopNotice, StopStatus};
pub use window::{hits, is_claude_account, is_claude_subscription, resume_at, window_label, Hit};

// Имена, которые тесты берут через `use super::*` (как до разбиения на подмодули).
#[cfg(test)]
use {
    crate::claude_api::{ChatItem, OutgoingMessage, PermissionMode, SessionEvent, SessionState, SessionStatus, SharedBackend, TaskFilter, ToolStatus},
    crate::types::{DeskEvent, LimitAccount, LimitsInfo, PushMessage},
    std::time::Duration,
    async_trait::async_trait,
    chrono::{DateTime, Utc},
    resume::chats_word,
    serde_json::{json, Value},
    config::DEFAULT_CONTINUE,
    window::iso,
};

const STATE_FILE: &str = "claude-stop.json";

// ---------- движок ----------

pub struct ClaudeStop {
    pub cfg: StopConfig,
    path: PathBuf,
    state: Mutex<StopState>,
    wake: Notify,
    resuming: AtomicBool,
}

impl ClaudeStop {
    pub fn load(cfg: StopConfig, data_dir: &Path) -> Arc<ClaudeStop> {
        let path = data_dir.join(STATE_FILE);
        let state = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Arc::new(ClaudeStop { cfg, path, state: Mutex::new(state), wake: Notify::new(), resuming: AtomicBool::new(false) })
    }

    fn save(&self, st: &StopState) {
        if crate::util::write_json_pretty(&self.path, st).is_err() {
            tracing::warn!("не записать {}", self.path.display());
        }
    }

    /// Свежие цифры пришли (ход закончился): проверить порог сейчас, а не по таймеру.
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    pub fn is_resuming(&self) -> bool {
        self.resuming.load(Ordering::SeqCst)
    }

    pub async fn snapshot(&self) -> StopState {
        self.state.lock().await.clone()
    }

    /// Остановлен ли Claude целиком: время ближайшего сброса.
    pub async fn stopped_until(&self) -> Option<Option<String>> {
        let st = self.state.lock().await;
        st.stopped_since.as_ref().map(|_| st.earliest_resume())
    }
}

#[cfg(test)]
mod tests;
