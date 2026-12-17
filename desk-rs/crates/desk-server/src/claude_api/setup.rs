use super::*;

// ---------- что сервер передаёт в сессию ----------

/// Порт `projects.ts::ClaudeSetup` (+ папка вложений): где и с чем запускать Claude проекта.
/// Тот же тип, что у `desk_claude`: последней из `additional_directories` идёт папка вложений
/// проекта (`DATA_DIR/uploads/<проект>`, сервер её уже создал).
pub use desk_claude::ClaudeSetup as SessionSetup;

/// Как запускать `claude`: учётка — CLIProxy (`cliproxy.ts`), не вход в `~/.claude`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLaunch {
    /// `ANTHROPIC_BASE_URL` для процесса claude (без `/` в конце).
    pub base_url: String,
    /// `ANTHROPIC_AUTH_TOKEN` (`CLIPROXY_CLIENT_KEY`). Из окружения процесса claude нужно
    /// убрать `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL` и поставить эти.
    pub auth_token: String,
    /// `claude.executable` из конфига; `None` — искать `claude` самостоятельно.
    pub executable: Option<String>,
    /// `claude.model` из конфига (модель по умолчанию; `None` — из настроек Claude Code).
    pub default_model: Option<String>,
}

/// Порт `CreateSessionOptions` + то, что TS брал из глобалов.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateSession {
    pub project_id: String,
    pub task_key: Option<String>,
    pub coordinator: bool,
    pub title: String,
    /// sdkSessionId для продолжения (`--resume`). Сервер уже проверил, что такая сессия не
    /// крутится (иначе вернул бы её состояние), и подгрузил `history`.
    pub resume: Option<String>,
    pub permission_mode: Option<PermissionMode>,
    /// Модель из запроса; `None` — `launch.default_model`.
    pub model: Option<String>,
    /// История из транскрипта (для `resume`); показывается до первого нового сообщения.
    pub history: Vec<ChatItem>,
    pub setup: SessionSetup,
    pub launch: ClaudeLaunch,
}

/// Картинка, которая уходит модели блоком `image` (base64 без `data:`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InlineImage {
    pub mime: String,
    pub data: String,
}

/// Сообщение пользователя, уже собранное сервером (`DeskSession.send`).
#[derive(Debug, Clone, PartialEq)]
pub struct OutgoingMessage {
    /// Что показать в ленте (элемент `user`): текст без контекста и строк вложений.
    pub display_text: String,
    /// Был ли приложен `<desk-context>` (поле `withContext` элемента `user`).
    pub with_context: bool,
    /// Что получит модель: `[context, text, строки вложений].join("\n\n")` без пустых.
    pub prompt: String,
    /// Картинки до 5 МБ — ещё и блоками `image` после текста.
    pub images: Vec<InlineImage>,
    /// Вложения для элемента `user` (`None`/пусто — поля нет).
    pub attachments: Vec<ChatAttachment>,
}

/// Метка сообщений, которые пишет панель, а не владелец: модель видит, откуда указание, а лента
/// (`chatService.ts`) показывает их служебной строкой — и вживую, и после перечитывания транскрипта.
pub const PANEL_MARK: &str = "[S.L.V.S.]";

impl OutgoingMessage {
    /// Сообщение панели целиком (продолжить после сбоя, смены модели, перезапуска).
    pub fn panel(text: &str) -> Self {
        let text = format!("{PANEL_MARK} {text}");
        OutgoingMessage { display_text: text.clone(), with_context: false, prompt: text, images: vec![], attachments: vec![] }
    }
}

// ---------- ошибки ----------

/// Ошибка бэкенда. Сервер отвечает `{ "error": message }` с кодом [`ClaudeError::status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeError {
    /// «Сессия не найдена или уже закрыта» (в TS это 500).
    SessionNotFound,
    /// «Запрос уже обработан», «Сессия завершена» и т. п. (в TS это 500).
    Failed(String),
    /// Некорректный запрос (400).
    BadRequest(String),
    /// Реализации ещё нет (501).
    NotImplemented,
}

impl ClaudeError {
    pub fn status(&self) -> u16 {
        match self {
            Self::SessionNotFound | Self::Failed(_) => 500,
            Self::BadRequest(_) => 400,
            Self::NotImplemented => 501,
        }
    }
}

impl std::fmt::Display for ClaudeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionNotFound => f.write_str("Сессия не найдена или уже закрыта"),
            Self::Failed(m) | Self::BadRequest(m) => f.write_str(m),
            Self::NotImplemented => {
                f.write_str("Claude-сессии в Rust-версии панели ещё не реализованы (desk-claude)")
            }
        }
    }
}

impl std::error::Error for ClaudeError {}

pub type ClaudeResult<T> = Result<T, ClaudeError>;
