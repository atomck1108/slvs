use super::*;

/// Части элементов ленты — те же типы, что у `desk_claude` (JSON один и тот же): вопрос
/// `AskUserQuestion` и его варианты, субагент вызова Task/Agent, статусы инструмента и карточки
/// разрешения, уровень служебного сообщения.
pub use desk_claude::{AskOption, AskQuestion, NoticeLevel, PermissionStatus, SubagentInfo, ToolStatus};

/// `ChatItem`: элемент ленты чата, различается полем `kind`. Свой тип, а не `desk_claude`:
/// у `result` здесь `durationMs` дробное (наружу уходит `7002.0`), перевод — [`From`] в адаптере.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChatItem {
    #[serde(rename_all = "camelCase")]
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
    #[serde(rename_all = "camelCase")]
    Assistant {
        id: String,
        ts: String,
        text: String,
        streaming: bool,
        parent_id: Option<String>,
    },
    Thinking { id: String, ts: String, text: String },
    #[serde(rename_all = "camelCase")]
    Tool {
        id: String,
        ts: String,
        name: String,
        input: Value,
        status: ToolStatus,
        result: Option<String>,
        parent_id: Option<String>,
        /// Когда пришёл результат; нет — ещё идёт или прерван.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_ts: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<SubagentInfo>,
    },
    #[serde(rename_all = "camelCase")]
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
        /// Просит субагент: описание его задачи.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subagent: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Result {
        id: String,
        ts: String,
        cost_usd: f64,
        duration_ms: f64,
        turns: u32,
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

/// `SessionEvent`: то, что уходит в `/api/claude/sessions/:id/stream` (`data: <json>`).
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
    /// CLI что-то прислал (размышления, служебное): ход жив.
    Activity { at: String, what: String },
}

/// `StoredSession` — запись `DATA_DIR/sessions.json`.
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
}

/// `SessionsForContext` — ответ `GET /api/claude/sessions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionsForContext {
    pub active: Vec<SessionState>,
    pub stored: Vec<StoredSession>,
    /// Проект со своей доской: один чат проекта — куратор — и по чату на задачу (`board.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<serde_json::Value>,
}

/// `PermissionAnswer` — тело `POST /api/claude/sessions/:id/permission/:requestId`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionAnswer {
    Allow {
        /// «Разрешать всегда»: правило панели по проекту + предложенное Claude Code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<bool>,
        /// Ответы на `AskUserQuestion`: вопрос → ответ (уходят в `updatedInput.answers`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<BTreeMap<String, String>>,
        /// Сменить режим (одобрение плана): `setMode` с destination `session`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<PermissionMode>,
    },
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
}
