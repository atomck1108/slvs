//! Автоматическое переключение моделей: модель сессии недоступна (лимит подписки Claude, деньги или
//! квота провайдера, модель не поддерживается, 5xx подряд) — панель сама берёт следующую доступную
//! модель из цепочки роли (`models.fallback`: `default` — чаты, `curator`, `task` — агенты доски),
//! переключает сессию и повторяет сорванное сообщение (или «продолжай с того места»). Через границу
//! «подписка Claude ↔ другая модель» CLI перезапускается с `--resume`, чтобы слоты окружения
//! (`desk_claude::model_env`) совпали с новой моделью. Когда исходный провайдер снова доступен,
//! сессия на границе хода возвращается на свою модель (`returnToPreferred`).
//!
//! Повод присылает сессия (`desk_claude::failover`), остановка Claude на 95 % (`claude_stop/`) и
//! отправка сообщения в остановленный Claude (`claude_stop_desk::gate_message`). Состояние —
//! `DATA_DIR/failover.json`, цепочки из панели — `DATA_DIR/failover-chains.json`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::claude_api::{OutgoingMessage, SessionState, SessionStatus, SharedBackend, TaskFilter};
use crate::models::ModelEntry;
use crate::types::{DeskEvent, PushMessage};

pub use desk_claude::failover::{FailoverTrigger, CONTEXT_TOO_LARGE, MODEL_LIMIT};
use desk_claude::model_env::{crosses_subscription, is_claude_subscription};

mod config;
mod state;
mod pick;
mod engine;
mod switch;
mod tick;

pub use config::*;
pub use state::*;
pub use pick::*;
pub use engine::*;
pub use switch::*;

const STATE_FILE: &str = "failover.json";
const CHAINS_FILE: &str = "failover-chains.json";
const MAX_EVENTS: usize = 200;

/// Цепочка по умолчанию: подписка Claude (Opus) → Cursor → BotHub (только с `router.allowPaid`) →
/// остальные провайдеры с ключами в CLIProxy. Группа `<маршрут>/*` раскрывается в модели маршрута
/// из списка CLIProxy, сначала того же семейства, что и исходная модель.
pub const DEFAULT_CHAIN: [&str; 4] = ["opus", "cursor/*", "bothub/*", "*"];

/// Модели без вызова инструментов: агенту доски и куратору не годятся.
const NO_TOOLS: [&str; 10] = ["embedding", "embed-", "whisper", "tts", "dall-e", "-image", "image-gen", "moderation", "rerank", "transcribe"];

// ---------- окружение ----------

/// Что движку нужно от панели (в тестах — подделка).
#[async_trait]
pub trait FailoverEnv: Send + Sync {
    fn backend(&self) -> SharedBackend;
    /// Список моделей CLIProxy с отметками исчерпанных провайдеров.
    async fn models(&self) -> Vec<ModelEntry>;
    async fn claude_stopped(&self) -> bool;
    fn allow_paid(&self) -> bool;
    /// Модель роли по умолчанию (проект, доска).
    fn default_model(&self, project_id: &str, role: Role) -> Option<String>;
    /// Закрыть сессию и поднять её разговор заново (`--resume`) на модели `model` — с окружением
    /// под эту модель; id новой.
    /// `fresh` — не `--resume`, а новый разговор с передачей дел (куратор и агент доски на модели с
    /// окном меньше нынешнего разговора); прежний разговор остаётся в старых чатах.
    async fn restart(&self, s: &SessionState, role: Role, model: Option<String>, fresh: bool) -> anyhow::Result<String>;
    /// Карточка задачи доски: текущая модель и причина (`None` — вернулась на свою).
    async fn task_switched(&self, project_id: &str, task_id: &str, model: Option<&str>, reason: Option<&str>);
    /// Карточка задачи доски: пауза — нет модели не слабее своей (`None` — пауза кончилась).
    async fn task_paused(&self, _project_id: &str, _task_id: &str, _reason: Option<&str>) {}
    /// Заметка куратору о задаче (без пробуждения).
    async fn curator_note(&self, project_id: &str, task_id: &str, text: &str);
    /// Остановка Claude на 95 % больше не продолжает этот чат сама.
    async fn stop_touched(&self, id: &str, sdk: Option<&str>);
    fn emit(&self, event: DeskEvent);
    async fn push(&self, message: PushMessage);
    /// Перед проверкой возврата: снять старые отметки «исчерпан» по ошибке, чтобы попробовать свою
    /// модель снова (квоту не спросить — её проверяет первый ход; не прошёл — снова переключение).
    async fn refresh(&self) {}
    /// Проверочный запрос к своей модели перед возвратом: `true` — провайдер ответил.
    async fn probe(&self, _model: Option<&str>) -> bool {
        true
    }
    /// Куратор и агент доски: снимок записей перед разрывом (ждать недолго).
    async fn checkpoint(&self, _s: &SessionState) {}
    /// Бюджет выжимки прежнего разговора в передаче дел (`board.context.handoffTokens`).
    fn handoff_tokens(&self) -> u64 {
        desk_claude::digest::DEFAULT_TOKENS
    }
    /// Сообщение после смены модели: в начало — передача дел и план (`board::memory`).
    async fn handoff(&self, _session_id: &str, _reason: &str, msg: OutgoingMessage) -> OutgoingMessage {
        msg
    }
    /// Разрыв без сообщения (возврат на свою модель): передача дел — со следующим ходом.
    fn mark(&self, _s: &SessionState, _reason: &str) {}
    /// Модель сессии сменилась автоматикой (`by`: `failover`, `return`): «последняя модель».
    fn model_changed(&self, _s: &SessionState, _model: Option<&str>, _by: &str) {}
}

// ---------- движок ----------

/// Чем кончилась попытка переключить.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Переключено; `id` — сессия (новая, если был перезапуск); `sent` — сообщение ушло.
    Switched { id: String, to: Option<String>, restarted: bool, sent: bool },
    /// Не на что: все модели цепочки недоступны.
    NoTarget,
    /// Слишком много переключений за час.
    Capped,
    /// Выключено или уже идёт переключение этой сессии.
    Skipped,
}

pub struct Failover {
    pub cfg: FailoverConfig,
    path: PathBuf,
    chains_path: PathBuf,
    state: Mutex<State>,
    saved: Mutex<Saved>,
    busy: Mutex<HashSet<String>>,
    batch: Mutex<Vec<SwitchEvent>>,
    batch_pending: AtomicBool,
    /// Сессии, начатые заново из-за «запрос слишком большой»: второй такой повод — уже смена модели.
    rolled: Mutex<HashSet<String>>,
}

#[cfg(test)]
mod tests;
