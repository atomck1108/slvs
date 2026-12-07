//! Окружение движка: что ему нужно от панели.

use std::sync::Arc;

use async_trait::async_trait;

use super::proxy::Proxy;
use super::state::Pending;
use crate::claude_api::{SessionState, SharedBackend};
use crate::types::{DeskEvent, LimitsInfo, PushMessage};

/// Что движку нужно от панели (в тестах — подделка).
#[async_trait]
pub trait StopEnv: Send + Sync {
    fn backend(&self) -> SharedBackend;
    /// Управляющий API CLIProxy; `None` — нет `CLIPROXY_MANAGEMENT_KEY`.
    fn proxy(&self) -> Option<Arc<dyn Proxy>>;
    async fn limits(&self, fresh: bool) -> LimitsInfo;
    /// Модель сессии по умолчанию (`claude.model` проекта).
    fn default_model(&self, project_id: &str) -> Option<String>;
    /// Поднять закрытую сессию (`--resume` с её sdkSessionId, папкой, моделью и режимом); id новой.
    async fn reopen(&self, p: &Pending) -> anyhow::Result<String>;
    fn emit(&self, event: DeskEvent);
    async fn push(&self, message: PushMessage);
    /// Ход чата прерван остановкой: переключить его на следующую модель цепочки (`failover.rs`) и
    /// продолжить там. `true` — переключено, ждать сброса не нужно (и продолжать после него тоже).
    async fn failover(&self, _session: &SessionState, _until: Option<String>) -> bool {
        false
    }
}
