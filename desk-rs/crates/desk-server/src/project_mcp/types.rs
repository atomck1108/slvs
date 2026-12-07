//! Типы MCP проекта: определения, изменения, виды для окна «MCP» и файлы хранилища.

use super::*;

/// `mcp` в конфиге.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfig {
    /// `mcp.curatorAutoApprove`: изменения куратора без карточки владельца (кроме `sh -c` и т.п.).
    pub curator_auto_approve: bool,
}

impl McpConfig {
    pub fn from_config(v: &Value) -> McpConfig {
        McpConfig { curator_auto_approve: v.get("curatorAutoApprove").and_then(Value::as_bool).unwrap_or(false) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Add,
    Update,
    Remove,
}

/// Изменение списка: от владельца применяется сразу, от куратора — ждёт карточки (`pending`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub id: String,
    pub op: Op,
    pub name: String,
    /// Определение (уже проверенное: команда — полный путь). Для `remove` — нет.
    #[serde(default)]
    pub def: Option<Value>,
    /// Предложенные инструменты «только чтение» (действуют после одобрения владельцем).
    #[serde(default)]
    pub readonly_tools: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// Переменные, которые нужны серверу (`${env:ИМЯ}` и объявленные): владелец заполняет их в `keys.env`.
    #[serde(default)]
    pub required_env: Vec<String>,
    /// `curator` или `owner`.
    pub by: String,
    pub at: String,
    /// Команда — строка оболочки или интерпретатора (`sh -c`, `python -c`): только с одобрения владельца.
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Откуда: «куратор», «Cursor ~/.cursor/mcp.json»…
    #[serde(default)]
    pub source: Option<String>,
    /// Проверка безопасности (`security_scan.rs`): до неё карточку не одобрить.
    #[serde(default)]
    pub scan: Option<crate::security_scan::Verdict>,
}

/// `<id>.json`: определения (секреты — только здесь) и ждущие изменения.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct StoreFile {
    #[serde(rename = "mcpServers", default)]
    pub(super) servers: Map<String, Value>,
    #[serde(default)]
    pub(super) pending: Vec<Change>,
}

/// Итог проверки сервера (без секретов).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeSummary {
    pub ok: bool,
    pub at: String,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub tools: Option<usize>,
    #[serde(default)]
    pub tool_names: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub stderr: Option<String>,
}

/// Сведения о сервере без секретов (`<id>.meta.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMeta {
    #[serde(default)]
    pub note: Option<String>,
    /// Отмечены владельцем «только чтение»: без карточки разрешения.
    #[serde(default)]
    pub readonly_tools: Vec<String>,
    /// По правилам известных серверов (ClickHouse, Postgres, Grafana).
    #[serde(default)]
    pub flavor_tools: Vec<String>,
    /// Что добавлено для «только чтения» правилами известных серверов.
    #[serde(default)]
    pub added: Vec<String>,
    /// Предложены куратором при авто-одобрении, ждут отметки владельца.
    #[serde(default)]
    pub proposed_readonly: Vec<String>,
    #[serde(default)]
    pub required_env: Vec<String>,
    #[serde(default)]
    pub added_by: String,
    #[serde(default)]
    pub added_at: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub shell: bool,
    #[serde(default)]
    pub probe: Option<ProbeSummary>,
    /// Итог проверки безопасности при добавлении.
    #[serde(default)]
    pub scan: Option<crate::security_scan::Verdict>,
    /// Владелец одобрил вопреки находкам HIGH: причина.
    #[serde(default)]
    pub override_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetaFile {
    #[serde(default)]
    pub(super) servers: BTreeMap<String, ServerMeta>,
    /// Когда список последний раз менялся: сессии, начатые раньше, предлагают перезапуск.
    #[serde(default)]
    pub(super) changed_at: Option<String>,
}

/// Переменная или заголовок для показа: значение скрыто, видно только `${env:ИМЯ}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VarView {
    pub name: String,
    pub value: String,
}

/// Сервер для окна «MCP» и `list_mcp` куратора: без значений-секретов.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    pub name: String,
    /// `stdio`, `http` или `sse`.
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub env: Vec<VarView>,
    pub headers: Vec<VarView>,
    /// `ok`, `error`, `unknown` (ещё не проверяли), `needs_env` (не заполнены переменные).
    pub status: String,
    pub missing_env: Vec<String>,
    pub required_env: Vec<String>,
    pub tools: Option<usize>,
    pub tool_names: Vec<String>,
    pub probe_error: Option<String>,
    pub probe_stderr: Option<String>,
    pub probed_at: Option<String>,
    /// Без карточки: отмеченные владельцем и по правилам известных серверов.
    pub readonly_tools: Vec<String>,
    pub proposed_readonly: Vec<String>,
    pub added: Vec<String>,
    pub note: Option<String>,
    pub source: Option<String>,
    pub added_by: String,
    pub shell: bool,
    pub scan: Option<crate::security_scan::Verdict>,
    pub override_reason: Option<String>,
    /// `prod-import` — сервер MCP прода из импорта Cursor/Claude (меняется там, не здесь).
    pub managed: Option<String>,
}

/// Ждущее изменение — карточка владельцу.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeView {
    pub id: String,
    pub op: Op,
    pub name: String,
    /// Определение со скрытыми секретами.
    pub definition: Option<Value>,
    pub readonly_tools: Vec<String>,
    pub note: Option<String>,
    pub required_env: Vec<String>,
    pub missing_env: Vec<String>,
    pub by: String,
    pub at: String,
    pub shell: bool,
    pub warnings: Vec<String>,
    pub source: Option<String>,
    pub scan: Option<crate::security_scan::Verdict>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpList {
    pub project: String,
    pub servers: Vec<ServerView>,
    pub pending: Vec<ChangeView>,
    pub changed_at: Option<String>,
    pub auto_approve: bool,
    pub config_file: String,
    pub keys_file: String,
}

/// Сервер Bothub из импорта (`prod_mcp/`) для общего списка проекта.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub name: String,
    pub transport: String,
    pub command: Option<String>,
    pub read_tools: Vec<String>,
    pub source: String,
    pub notes: Vec<String>,
}

/// Файл `--mcp-config` для сессии и что разрешено без карточки.
#[derive(Debug, Clone, PartialEq)]
pub struct RunConfig {
    pub file: String,
    pub servers: Vec<String>,
    pub allowed: Vec<String>,
    /// Серверы, которым не хватает переменных (не подключены).
    pub skipped: Vec<(String, Vec<String>)>,
}

/// Ввод изменения от куратора или из окна «MCP».
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proposal {
    pub op: Option<Op>,
    pub name: String,
    pub def: Option<Value>,
    pub readonly_tools: Vec<String>,
    pub note: Option<String>,
    pub required_env: Vec<String>,
    pub source: Option<String>,
}
