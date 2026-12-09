//! Одна сессия Claude Code (`DeskSession` из claude.ts): процесс `claude`, чат, карточки разрешений.
//!
//! Подмодули: [`env`] — окружение процесса, [`input`] — сообщение пользователя, [`lifecycle`] — запуск,
//! вывод, выход и перезапуск, [`send`] — отправка и очередь, [`permission`] — разрешения и режимы,
//! [`guards`] — наблюдение за ходом (исчерпание, смена модели, петля), [`events`] — применение событий
//! stream-json, [`parse`] — чистый разбор событий.

mod env;
mod events;
mod guards;
mod input;
mod lifecycle;
mod parse;
mod permission;
mod send;

pub use env::{add_privacy_env, EnvSource, PRIVACY_ENV, STREAM_IDLE_MS};
pub use input::UserInput;
pub use parse::{assistant_error, rejects_images, reported_model};
pub use permission::agtx_guard;

use input::merge_inputs;
use parse::{error_text, stderr_error};

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{bail, Context};
use serde_json::{json, Map, Value};
use tokio::sync::{broadcast, mpsc};

use crate::host::ClaudeHost;
use crate::process::{CliProcess, ExitInfo, Incoming, SpawnOptions};
use crate::protocol::{
    control_error, control_success, hook_matcher, pre_tool_use_deny, user_message, AssistantMessage, CanUseToolRequest,
    CliMessage, ControlRequestEnvelope, HookCallbackRequest, IncomingRequest, InitializeRequest, PermissionResult, ResultMessage,
    SystemMessage, UserMessage,
};
use crate::rules::{remember_preview, PermissionRules};
use crate::session_log::SessionLog;
use crate::setup::{CliArgs, ClaudeSetup};
use crate::store::{NewStoredSession, SessionStore};
use crate::transcript::{parse_questions, Transcript};
use crate::types::{
    ChatAttachment, ChatItem, InlineImage, ManagerEvent, McpStatus, NoticeLevel, PermissionAnswer, PermissionModeName,
    PermissionStatus, SavedAttachment, SessionEvent, SessionState, SessionStatus, ToolStatus, TurnInfo,
};
use crate::uploads::{attachment_lines, Uploads};
use crate::util::{new_id, now_iso};

/// Ёмкость канала событий сессии. Отставший подписчик получает `Lagged` и должен переподписаться (снимок).
pub const EVENT_CAPACITY: usize = 4096;
/// Сколько последних элементов ленты уходит в снимке подписки.
pub const SNAPSHOT_ITEMS: usize = 80;

const HOOK_ID: &str = "hook_0";
/// `SessionEvent::Activity` — не чаще раза в столько.
const ACTIVITY_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// Общее для всех сессий менеджера.
pub struct Shared {
    pub executable: PathBuf,
    pub default_model: Option<String>,
    pub env: EnvSource,
    pub store: SessionStore,
    pub rules: PermissionRules,
    pub uploads: Uploads,
    pub host: Arc<dyn ClaudeHost>,
    pub events: broadcast::Sender<ManagerEvent>,
    /// Папка журналов сессий (`DATA_DIR/logs/sessions`); `None` — без журналов.
    pub logs_dir: Option<PathBuf>,
    /// `loopGuard` конфига (`crate::loop_guard`).
    pub loop_guard: crate::loop_guard::LoopGuardConfig,
    /// `chat.sendDuringTurn = queue`: сообщения во время хода ждут его конца (по умолчанию — сразу в CLI).
    pub queue_during_turn: std::sync::atomic::AtomicBool,
    /// Живые сессии: id панели → id разговора CLI. Диагностика защиты от петли: два процесса на
    /// одном разговоре тоже дают «повторы».
    pub live_sdk: Mutex<HashMap<String, String>>,
    /// Повторов с 5xx/429 до повода сменить модель (`crate::failover::on_retry`).
    pub failover_retries: u64,
    /// Пределы запроса провайдеров и окна моделей: проверка перед `--resume` (`crate::oversize`).
    pub context_limits: crate::oversize::ContextLimits,
}

impl Shared {
    fn bus(&self, event: ManagerEvent) {
        let _ = self.events.send(event);
    }
}

/// Как запускать `claude` для одной сессии; `None` — из настроек менеджера.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    pub executable: Option<PathBuf>,
    pub env: Option<EnvSource>,
    pub default_model: Option<String>,
}

/// Параметры новой сессии (`CreateSessionOptions`).
#[derive(Debug, Clone, Default)]
pub struct SessionOptions {
    pub project_id: String,
    pub task_key: Option<String>,
    pub coordinator: bool,
    pub title: String,
    pub resume: Option<String>,
    pub permission_mode: Option<PermissionModeName>,
    pub model: Option<String>,
    pub history: Vec<ChatItem>,
    pub launch: Launch,
    /// Передача дел: уходит в начало первого сообщения нового разговора (не показывается в ленте).
    pub handoff: Option<String>,
    /// Новый разговор вместо `--resume` этого (большой для провайдера): прежняя часть.
    pub rolled_from: Option<String>,
    /// Почему не `--resume` (для заметки в ленте).
    pub rolled_why: Option<String>,
}

struct PendingPermission {
    control_request_id: String,
    tool_name: String,
    input: Map<String, Value>,
    suggestions: Option<Vec<Value>>,
    tool_use_id: Option<String>,
    /// Повтор вызова, который проверка безопасности CLI в авто-режиме отклонила молча (`on_safety_check`).
    safety: bool,
}

struct Inner {
    state: SessionState,
    transcript: Transcript,
    pending: HashMap<String, PendingPermission>,
    streamed: HashMap<u64, String>,
    stream_queue: VecDeque<String>,
    stream_message_id: String,
    last_total_cost: f64,
    /// Вызовы API текущего хода и прошлый итог `result.usage` (токены хода).
    turn_calls: crate::usage::TurnCalls,
    last_result_usage: Option<crate::usage::TokenUsage>,
    last_activity: Instant,
    /// Сбой классификатора авто-режима уже обработан (до следующего явного выбора режима).
    classifier_outage: bool,
    /// Проверка безопасности CLI отказала в авто-режиме без вопроса: сессия временно в `default`,
    /// здесь режим, который вернуть после решения владельца (`DeskSession::on_safety_check`).
    safety_restore: Option<PermissionModeName>,
    /// В этом ходе уже прервали из-за исчерпанного провайдера.
    exhausted_interrupted: bool,
    /// Ушла команда `/clear`: CLI выдаст новый id разговора в том же процессе — это очистка, не новый чат.
    clearing: bool,
    /// Идёт очистка контекста (`begin_clear` … `end_clear`): сообщения владельца ждут в очереди —
    /// видны в ленте сразу, а в CLI уходят после `/clear` с передачей дел.
    clear_hold: bool,
    /// Ход `/clear` без пузыря и итога в ленте: служебный, владельцу виден только итог очистки.
    quiet_turn: bool,
    /// Повод сменить модель уже отправлен панели (`crate::failover`); сообщения хода ждут повтора.
    failover: Option<crate::failover::FailoverTrigger>,
    /// Защита от петли текущего хода (`crate::loop_guard`).
    loop_guard: crate::loop_guard::LoopGuard,
    /// Петля в этом ходе: запись на доску заблокирована.
    loop_blocked: bool,
    /// В этом ходе уже прервали из-за петли.
    loop_interrupted: bool,
    /// Ход, который сейчас идёт (сообщение ушло в CLI, `result` ещё не пришёл).
    turn: Option<TurnTrack>,
    /// Сообщения, пришедшие во время хода: уйдут одним сообщением, когда ход закончится.
    queue: Vec<Queued>,
    /// Не отправлять очередь по `result` (идёт «сменить модель и повторить»).
    hold_queue: bool,
    /// Сообщения хода, закрытого прерыванием во время «сменить модель и повторить».
    last_turn_inputs: Option<Vec<UserInput>>,
    /// Сообщения, вставленные в прошлый ход посреди него. CLI мог не успеть их взять и отвечает на
    /// них отдельным ходом после `result`: тогда по первому событию модели ход открывается заново.
    late_inputs: Vec<UserInput>,
    activity_sent: Option<Instant>,
    /// Передача дел для первого сообщения (`SessionOptions::handoff`).
    handoff: Option<String>,
    /// Модель из `system/init` CLI и из последнего ответа (журнал хода).
    init_model: Option<String>,
    answer_model: Option<String>,
    /// Ход прервал владелец («Стоп»): его ошибку не продолжать самим.
    owner_interrupted: bool,
    /// Сколько раз подряд ход продолжен сам после обрыва (`[ede_diagnostic]`, сбой прокси); предел — 1.
    auto_continued: u32,
    /// Текущая папка оболочки из хука PreToolUse (`cwd` CLI: после `cd` в подпапку она другая, чем
    /// папка запуска): по `tool_use_id` вызова Bash и последняя. Относительные пути команды правила
    /// автономии читают от неё (`autonomy::Trusted::at`).
    shell_cwd: crate::autonomy::ShellCwd,
}

struct TurnTrack {
    started: Instant,
    first_event: Option<Instant>,
    first_token: Option<Instant>,
    /// Что ушло в CLI за этот ход (для повтора на другой модели).
    inputs: Vec<UserInput>,
    /// Из них отправленные посреди хода (`chat.sendDuringTurn = immediate`, «отправить сейчас»).
    injected: Vec<UserInput>,
    images: usize,
}

struct Queued {
    item_id: String,
    input: UserInput,
}

fn ms(d: std::time::Duration) -> u128 {
    d.as_millis()
}

pub struct DeskSession {
    id: String,
    shared: Arc<Shared>,
    /// Режим «в рамках проекта — без вопросов»; выключен, если у проекта нет `autonomy`.
    trusted: crate::autonomy::Trusted,
    inner: Mutex<Inner>,
    events: broadcast::Sender<SessionEvent>,
    process: CliProcess,
    /// Модель, с которой запущен процесс: по ней выставлены слоты окружения (`model_env`).
    spawn_model: Option<String>,
    /// Переменные модели окружения процесса (`ANTHROPIC_MODEL`, слоты): по ним видно, во что CLI
    /// разрешит алиас при `set_model`.
    launch_env_models: Vec<(String, String)>,
    /// Какую прошлую сессию продолжает (`--resume`): CLI может выдать новый id, а повторный
    /// «продолжить» той же сессии не должен поднимать второй процесс.
    resumed_from: Option<String>,
}

/// Начало ошибки `set_model`, после которой панель перезапускает процесс на новой модели.
pub const NEEDS_RESTART: &str = "смена модели требует перезапуска сессии";

impl DeskSession {
    /// Продолжает ли эта сессия разговор `sdk_id` (по исходному `--resume` или текущему id CLI).
    pub fn continues(&self, sdk_id: &str) -> bool {
        self.resumed_from.as_deref() == Some(sdk_id) || self.state().sdk_session_id.as_deref() == Some(sdk_id)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn state(&self) -> SessionState {
        self.inner.lock().unwrap().state.clone()
    }

    pub fn items(&self) -> Vec<ChatItem> {
        self.inner.lock().unwrap().transcript.items.clone()
    }

    /// Текст последнего ответа модели (элемент `Assistant` с текстом, самый поздний).
    pub fn last_assistant_text(&self) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner.transcript.items.iter().rev().find_map(|i| match i {
            ChatItem::Assistant { text, parent_id: None, .. } if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        })
    }

    /// Снимок и подписка на события после него (без пропусков и повторов). В снимке — последние
    /// [`SNAPSHOT_ITEMS`] элементов: длинная лента открывается сразу, старое — [`Self::items_before`].
    pub fn subscribe(&self) -> (SessionEvent, broadcast::Receiver<SessionEvent>) {
        let inner = self.inner.lock().unwrap();
        let rx = self.events.subscribe();
        let items = &inner.transcript.items;
        let older = items.len().saturating_sub(SNAPSHOT_ITEMS);
        (SessionEvent::Snapshot { state: inner.state.clone(), items: items[older..].to_vec(), older }, rx)
    }

    /// До `limit` элементов ленты перед элементом `before` (нет такого — пусто) и сколько ещё раньше.
    pub fn items_before(&self, before: &str, limit: usize) -> (Vec<ChatItem>, usize) {
        let inner = self.inner.lock().unwrap();
        let items = &inner.transcript.items;
        let Some(end) = items.iter().position(|i| i.id() == before) else { return (Vec::new(), 0) };
        let start = end.saturating_sub(limit);
        (items[start..end].to_vec(), start)
    }

    /// Подписка одним каналом: первым — снимок; отставший приёмник получает новый снимок.
    /// Отписка — drop получателя.
    pub fn subscribe_channel(self: &Arc<Self>) -> mpsc::UnboundedReceiver<SessionEvent> {
        let (tx, out) = mpsc::unbounded_channel();
        let (snapshot, mut rx) = self.subscribe();
        let _ = tx.send(snapshot);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    ev = rx.recv() => match ev {
                        Ok(ev) => {
                            if tx.send(ev).is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let Some(session) = weak.upgrade() else { break };
                            let (snapshot, fresh) = session.subscribe();
                            rx = fresh;
                            if tx.send(snapshot).is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                }
            }
        });
        out
    }

    /// Сколько подписчиков (открытых вкладок) у сессии.
    pub fn listener_count(&self) -> usize {
        self.events.receiver_count()
    }

    pub fn last_activity(&self) -> Instant {
        self.inner.lock().unwrap().last_activity
    }

    pub fn pid(&self) -> Option<u32> {
        self.process.pid()
    }

    /// Файл журнала этой сессии.
    pub fn log_path(&self) -> Option<PathBuf> {
        self.process.log().path().map(PathBuf::from)
    }

    fn log(&self, kind: &str, text: &str) {
        self.process.log().write(kind, text);
    }

    // ---------- события ----------

    fn emit(&self, event: SessionEvent) {
        let _ = self.events.send(event);
    }

    fn upsert(&self, inner: &mut Inner, item: ChatItem) {
        let item = inner.transcript.upsert(item);
        self.emit(SessionEvent::Item { item });
    }

    /// Сессия продолжает разговор `prev` новым разговором (прежний был слишком большой для провайдера).
    pub fn set_rolled_from(&self, prev: &str) {
        let mut inner = self.inner.lock().unwrap();
        self.set_state(&mut inner, |s| s.rolled_from = Some(prev.to_string()));
    }

    /// Заметка в ленте чата без хода модели (доска S.L.V.S.: трафик агентов у куратора).
    pub fn post_notice(&self, text: &str) {
        let mut inner = self.inner.lock().unwrap();
        self.notice(&mut inner, NoticeLevel::Info, text);
    }

    fn notice(&self, inner: &mut Inner, level: NoticeLevel, text: impl Into<String>) {
        let item = inner.transcript.notice(level, text);
        self.emit(SessionEvent::Item { item });
    }

    fn set_state(&self, inner: &mut Inner, patch: impl FnOnce(&mut SessionState)) {
        patch(&mut inner.state);
        self.emit(SessionEvent::State { state: inner.state.clone() });
    }

    fn set_status(&self, inner: &mut Inner, status: SessionStatus) {
        self.set_state(inner, |s| s.status = status);
    }

    fn finished(inner: &Inner) -> bool {
        matches!(inner.state.status, SessionStatus::Closed | SessionStatus::Error)
    }

    fn settle_status(&self, inner: &mut Inner) {
        if Self::finished(inner) {
            return;
        }
        let status = if !inner.pending.is_empty() {
            SessionStatus::Waiting
        } else if inner.state.status == SessionStatus::Waiting {
            SessionStatus::Running
        } else {
            inner.state.status
        };
        self.set_status(inner, status);
    }

}
