//! Типы панели: сериализуются ровно в JSON из `workspaCE/shared/types.ts`
//! (SessionState, ChatItem, SessionEvent, PermissionAnswer, StoredSession …).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// `PermissionModeName` из shared/types.ts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionModeName {
    Default,
    AcceptEdits,
    BypassPermissions,
    Plan,
    DontAsk,
    Auto,
}

impl PermissionModeName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::BypassPermissions => "bypassPermissions",
            Self::Plan => "plan",
            Self::DontAsk => "dontAsk",
            Self::Auto => "auto",
        }
    }
}

impl fmt::Display for PermissionModeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PermissionModeName {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "default" => Self::Default,
            "acceptEdits" => Self::AcceptEdits,
            "bypassPermissions" => Self::BypassPermissions,
            "plan" => Self::Plan,
            "dontAsk" => Self::DontAsk,
            "auto" => Self::Auto,
            _ => anyhow::bail!("Неизвестный режим разрешений: {s}"),
        })
    }
}

/// `SessionStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    Starting,
    Idle,
    Running,
    Waiting,
    Closed,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpStatus {
    pub name: String,
    pub status: String,
}

/// `SessionState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    pub id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub task_key: Option<String>,
    pub coordinator: bool,
    pub title: String,
    pub status: SessionStatus,
    pub permission_mode: Option<PermissionModeName>,
    pub model: Option<String>,
    pub cwd: String,
    pub cost_usd: f64,
    pub created_at: String,
    pub mcp: Vec<McpStatus>,
    pub error: Option<String>,
    /// Идёт ход: когда начался, первое событие и первый текст, повтор запроса, ошибка API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnInfo>,
    /// Модель, которая отказалась от картинок (по ошибке из CLIProxy) — панель предупредит до отправки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images_rejected_by: Option<String>,
    /// Модель, которой назвался ответ провайдера (`message.model`), если она отличается от выбранной:
    /// BotHub отвечает `anthropic/claude-…` на `bothub/claude-…`. Только для подсказки — маршрут,
    /// остановка Claude, расход и `set_model` смотрят на `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_model: Option<String>,
    /// У провайдера модели кончились деньги или квота (`exhaustion.rs`): полоса «BotHub: баланс
    /// исчерпан…» над полем ввода. Снимается первым удачным ответом или сменой модели.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted: Option<crate::exhaustion::ProviderExhausted>,
    /// Модель в ходе повторяет одно и то же (`loop_guard.rs`): полоса «похоже, она не видит
    /// результаты инструментов». Снимается следующим ходом.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_alert: Option<LoopAlert>,
    /// Размер контекста разговора по последнему ответу модели (вход + кэш, токены): по нему панель
    /// решает, влезет ли разговор в окно запасной модели (`desk-server/src/failover.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Сколько раз CLI сжал контекст (`compact_boundary`) в этом процессе: после сжатия куратор и
    /// агенты доски получают передачу дел (`desk-server/src/board/memory.rs`).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub compactions: u32,
    /// Модель, с которой запущен процесс CLI: по ней выставлены слоты окружения (`model_env`).
    /// Смена через границу подписки относительно неё — только перезапуском.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_model: Option<String>,
    /// Разговор начат заново вместо `--resume` этого (слишком большой для провайдера): прежняя часть.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rolled_from: Option<String>,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// Сработка защиты от петли в ходе.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopAlert {
    pub kind: crate::loop_guard::LoopKind,
    /// Сколько раз подряд (или в ходе) повторилось.
    pub count: usize,
    /// Что повторяется, коротко: ключ вызова или начало текста.
    pub what: String,
    /// С какого повтора ход прерывается сам; 0 — не прерывается.
    pub auto_interrupt_at: usize,
    /// Ход уже прерван защитой.
    pub interrupted: bool,
    /// Когда сработало впервые (ISO 8601).
    pub at: String,
}

/// Текущий ход сессии (для зависших ответов в панели).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInfo {
    /// Когда сообщение ушло в CLI (ISO 8601).
    pub started_at: String,
    /// Первое событие от CLI после отправки.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_event_at: Option<String>,
    /// Первый текст (дельта или блок) модели.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_token_at: Option<String>,
    /// Последний повтор запроса к API (`system/api_retry`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryInfo>,
    /// Последняя ошибка API в этом ходе («API Error: …», ошибка ассистента, stderr с ошибкой).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Сколько сообщений этого хода ушло в CLI.
    pub messages: usize,
    /// Идёт сжатие контекста (`/compact` или сжатие самого CLI): панель пишет это в полосе хода, не в ленте.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compacting: bool,
}

/// `system/api_retry` из stream-json Claude Code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryInfo {
    pub attempt: u64,
    pub max_retries: u64,
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u64>,
    /// Сколько CLI ждал заголовков ответа (`no_response.waited_ms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_ms: Option<u64>,
    pub at: String,
}

/// `AskQuestion`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskQuestion {
    pub question: String,
    pub header: String,
    pub multi_select: bool,
    pub options: Vec<AskOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AskOption {
    pub label: String,
    pub description: String,
}

/// Сведения о субагенте у вызова Task/Agent: карточка в ленте. Его собственные сообщения и
/// инструменты — элементы с `parent_id` = id этого вызова.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentInfo {
    /// Модель, на которой ответил субагент (из его первого ответа или метаданных CLI).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Запущен в фоне: результат вызова приходит сразу, конец — `task_notification`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

/// `ChatAttachment`: файл или картинка у сообщения; url — отдача через /api/claude/uploads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatAttachment {
    pub name: String,
    pub image: bool,
    pub url: String,
    /// Что случилось с файлом по дороге: «уменьшена с 7,4 до 1,2 МБ», «модель получит только путь».
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolStatus {
    Running,
    Ok,
    Error,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionStatus {
    Pending,
    Allowed,
    Denied,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoticeLevel {
    Info,
    Error,
}

/// `ChatItem`: элемент чата, `kind` — тег.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ChatItem {
    User {
        id: String,
        ts: String,
        text: String,
        with_context: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attachments: Option<Vec<ChatAttachment>>,
        /// В очереди панели: идёт ход, модели ещё не отправлено.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued: Option<bool>,
    },
    Assistant {
        id: String,
        ts: String,
        text: String,
        streaming: bool,
        parent_id: Option<String>,
    },
    Thinking {
        id: String,
        ts: String,
        text: String,
    },
    Tool {
        id: String,
        ts: String,
        name: String,
        input: Value,
        status: ToolStatus,
        result: Option<String>,
        parent_id: Option<String>,
        /// Когда пришёл результат (из истории — `timestamp` записи с `tool_result`); нет — ещё идёт
        /// или прерван.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_ts: Option<String>,
        /// Есть у вызовов Task/Agent, когда о субагенте что-то известно (модель, фон).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<SubagentInfo>,
    },
    Permission {
        id: String,
        ts: String,
        tool_name: String,
        tool_use_id: Option<String>,
        input: Value,
        title: Option<String>,
        description: Option<String>,
        reason: Option<String>,
        can_remember: bool,
        /// Что запомнит «Разрешать всегда» панели: части команды Bash или имя инструмента.
        remember_label: Option<Vec<String>>,
        /// Опасное действие: не предлагать одобрение одной кнопкой по умолчанию.
        default_to_no: bool,
        questions: Option<Vec<AskQuestion>>,
        status: PermissionStatus,
        /// Просит субагент: описание его задачи (`description` вызова Task/Agent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<String>,
    },
    Result {
        id: String,
        ts: String,
        cost_usd: f64,
        #[serde(deserialize_with = "lenient_u64")]
        duration_ms: u64,
        #[serde(deserialize_with = "lenient_u64")]
        turns: u64,
        is_error: bool,
        text: Option<String>,
        /// Что предложить владельцу после ошибки хода: `continue` — «Продолжить» (ход оборвался,
        /// разговор цел).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recover: Option<String>,
    },
    Notice {
        id: String,
        ts: String,
        level: NoticeLevel,
        text: String,
    },
}

impl ChatItem {
    pub fn id(&self) -> &str {
        match self {
            ChatItem::User { id, .. }
            | ChatItem::Assistant { id, .. }
            | ChatItem::Thinking { id, .. }
            | ChatItem::Tool { id, .. }
            | ChatItem::Permission { id, .. }
            | ChatItem::Result { id, .. }
            | ChatItem::Notice { id, .. } => id,
        }
    }
}

/// Целое из любого числа JSON (`7002` и `7002.0` — в JS одно и то же).
fn lenient_u64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let v = f64::deserialize(d)?;
    Ok(if v.is_finite() && v > 0.0 { v.round() as u64 } else { 0 })
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// `SessionEvent`: то, что уходит в SSE `/api/claude/sessions/:id/stream`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SessionEvent {
    /// Хвост ленты; `older` — сколько элементов раньше него не прислано (их отдаёт
    /// `GET /api/claude/sessions/:id/items?before=`). Ноль не пишется: так выглядит и полный снимок TS-сервера.
    Snapshot {
        state: SessionState,
        items: Vec<ChatItem>,
        #[serde(default, skip_serializing_if = "is_zero")]
        older: usize,
    },
    State { state: SessionState },
    Item { item: ChatItem },
    Delta { id: String, text: String },
    /// Элемент убран из ленты (сообщение снято из очереди).
    Removed { id: String },
    /// CLI что-то прислал (размышления, служебное): ход жив. Не чаще раза в несколько секунд.
    Activity { at: String, what: String },
}

/// `StoredSession`: запись в `sessions.json`. Неизвестные поля сохраняются как есть.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSession {
    pub sdk_session_id: String,
    pub project_id: String,
    pub task_key: Option<String>,
    /// Рабочая папка: по ней Claude Code ищет транскрипт.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<bool>,
    pub title: String,
    pub created_at: String,
    pub last_active_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `SessionsForContext`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionsForContext {
    pub active: Vec<SessionState>,
    pub stored: Vec<StoredSession>,
}

/// `PermissionAnswer`: ответ на карточку разрешения или вопрос.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionAnswer {
    Allow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Map<String, Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<PermissionModeName>,
    },
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}

/// Вложение, как его присылает фронт: base64 без префикса `data:`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingAttachment {
    pub name: String,
    #[serde(default)]
    pub mime: String,
    pub data: String,
}

/// Сохранённое вложение: путь на диске и, для небольших картинок, копия для блока image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAttachment {
    pub name: String,
    pub image: bool,
    pub url: String,
    pub path: std::path::PathBuf,
    pub inline: Option<InlineImage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub mime: String,
    pub data: String,
}

impl SavedAttachment {
    pub fn chat(&self) -> ChatAttachment {
        ChatAttachment { name: self.name.clone(), image: self.image, url: self.url.clone(), note: None }
    }
}

/// События уровня приложения (в TS — `bus` и push): панель решает, что с ними делать.
#[derive(Debug, Clone, PartialEq)]
pub enum ManagerEvent {
    /// Список сессий поменялся (`{ type: 'sessions-changed' }`).
    SessionsChanged,
    /// Claude закончил ход: мог закоммитить или поправить заметки (`tasks-changed`, source `claude`) — сбросить кэш git.
    TasksChanged { project: String },
    /// Claude ждёт разрешения или ответа: push на телефон.
    PermissionWaiting {
        session_id: String,
        project_id: String,
        task_key: Option<String>,
        session_title: String,
        /// «Bash: git push», «вопрос: …», «план на одобрение».
        what: String,
        /// Хэш-маршрут фронта: `#/p/<проект>/t/<задача>`.
        url: String,
        /// Тег уведомления: `perm:<id сессии>`.
        tag: String,
        /// id карточки (им же отвечают: `answer_permission`) — id запроса в реестре «Ждут решения».
        request_id: String,
        /// Инструмент: `Bash`, `Edit`, `AskUserQuestion`, `ExitPlanMode`…
        tool_name: String,
        /// Модель сессии (по сообщениям CLI): по ней панель пишет «Claude», «OpenAI», «Gemini»…
        model: Option<String>,
        /// Опасный вызов (`autonomy::Verdict::Danger`): решает только владелец, не куратор доски.
        dangerous: bool,
        /// Вызов целиком: команда Bash или вход инструмента (до 2000 знаков) — для куратора.
        detail: String,
        /// Вход инструмента как есть: уведомления владельцу показывают из него суть
        /// (описание Bash, путь и правку Edit, URL, вопросы с вариантами).
        input: Value,
        /// Почему CLI спрашивает (`decision_reason`): правило, путь вне рабочей папки…
        reason: Option<String>,
        /// Путь, из-за которого спрашивают (`blocked_path`): вне папок сессии.
        blocked_path: Option<String>,
        /// Можно ответить «Разрешать всегда» (как кнопка в чате): есть что запомнить панели или CLI.
        can_remember: bool,
        /// Что запомнит «Разрешать всегда» панели: части команды Bash или имя инструмента.
        remember_label: Vec<String>,
    },
    /// Карточка больше не ждёт: ответили (`Allowed`/`Denied`) или CLI отозвал запрос, сессия
    /// закрылась или упала (`Cancelled`).
    PermissionResolved { session_id: String, request_id: String, status: PermissionStatus },
    /// Ход закончился (итог `result`): удачно или ошибкой — панель снимает «ждёт продолжения»
    /// после удачного хода (`desk-server/src/failover.rs`).
    TurnEnded { session_id: String, is_error: bool },
    /// Ход закончился: сколько токенов он потратил (учёт моделей без цены, например `cursor/*`).
    TurnUsage(TurnUsage),
    /// У провайдера кончились деньги или квота: панель помечает его исчерпанным.
    ProviderExhausted { session_id: String, project_id: String, model: Option<String>, info: crate::exhaustion::ProviderExhausted },
    /// Повод сменить модель (`crate::failover`): панель выбирает следующую в цепочке и повторяет ход.
    Failover {
        session_id: String,
        project_id: String,
        task_key: Option<String>,
        coordinator: bool,
        model: Option<String>,
        trigger: crate::failover::FailoverTrigger,
    },
}

/// Токены одного хода сессии.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnUsage {
    pub session_id: String,
    pub sdk_session_id: Option<String>,
    pub project_id: String,
    pub model: Option<String>,
    /// id элемента `result` в ленте.
    pub result_id: String,
    pub usage: crate::usage::TokenUsage,
    /// Стоимость хода по оценке Claude Code (`total_cost_usd` минус прежний итог), $.
    pub cost_usd: f64,
    /// Длительность хода (`duration_ms` итога).
    pub duration_ms: u64,
    pub is_error: bool,
}

/// Что делать с сообщением владельца, пока идёт ход (`chat.sendDuringTurn` конфига панели).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SendDuringTurn {
    /// Сразу в stdin CLI, как в Claude: Claude Code вставит его в идущий ход на следующем шаге.
    /// Очередь остаётся только там, где сразу нельзя (повтор на другой модели, исчерпанный
    /// провайдер, ход, прерванный защитой от петли).
    #[default]
    Immediate,
    /// Как в Cursor: ждать конца хода в очереди панели и уйти одним сообщением.
    Queue,
}

impl SendDuringTurn {
    /// `{ "sendDuringTurn": "immediate" | "queue" }`; нет ключа или другое значение — `immediate`.
    pub fn from_config(chat: &Value) -> Self {
        match chat.get("sendDuringTurn").and_then(Value::as_str) {
            Some("queue") => Self::Queue,
            _ => Self::Immediate,
        }
    }
}

#[cfg(test)]
mod send_during_turn_tests {
    use super::SendDuringTurn;
    use serde_json::json;

    #[test]
    fn parses_chat_config() {
        assert_eq!(SendDuringTurn::from_config(&json!({})), SendDuringTurn::Immediate);
        assert_eq!(SendDuringTurn::from_config(&serde_json::Value::Null), SendDuringTurn::Immediate);
        assert_eq!(SendDuringTurn::from_config(&json!({ "sendDuringTurn": "queue" })), SendDuringTurn::Queue);
        assert_eq!(SendDuringTurn::from_config(&json!({ "sendDuringTurn": "immediate" })), SendDuringTurn::Immediate);
        assert_eq!(SendDuringTurn::from_config(&json!({ "sendDuringTurn": "???" })), SendDuringTurn::Immediate);
    }
}
