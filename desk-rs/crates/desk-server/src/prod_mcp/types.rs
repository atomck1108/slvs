use super::*;

/// Версии запасного пути (проверены: `tools/list`, отказ на запись, max_rows и statement_timeout у DBHub).
pub const CLICKHOUSE_PACKAGE: &str = "mcp-clickhouse==0.7.0";
pub const DBHUB_PACKAGE: &str = "@bytebase/dbhub@1.6.1";
pub const GRAFANA_VERSION: &str = "v1.6.3";

pub(super) const QUERY_TIMEOUT_SECS: &str = "30";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Clickhouse,
    Postgres,
    Grafana,
    /// Остальное для проекта: Redmine, GitLab, Sentry… (все инструменты спрашивают разрешение).
    Other,
}

impl Kind {
    /// Виды с запасным путём.
    pub const ALL: [Kind; 3] = [Kind::Clickhouse, Kind::Postgres, Kind::Grafana];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Clickhouse => "ClickHouse",
            Kind::Postgres => "Postgres",
            Kind::Grafana => "Grafana",
            Kind::Other => "Другие",
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Kind::Clickhouse => "clickhouse",
            Kind::Postgres => "postgres",
            Kind::Grafana => "grafana",
            Kind::Other => "other",
        }
    }

    /// Имя сервера запасного пути.
    pub fn fallback_name(self) -> String {
        format!("{}-{}", crate::ext::PROD_SERVER_PREFIX, self.id())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// Скопирован из настроек Cursor или Claude.
    Imported,
    /// Запасной путь: `<id>-prod-mcp.env` и обёртка.
    EnvFile,
}

/// Сервер в `<id>-prod.json` (без секретов: это и уходит в UI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub kind: Kind,
    pub origin: Origin,
    /// Откуда взят: «~/.claude.json (общий)», путь `.mcp.json`, «Claude Desktop», «<id>-prod-mcp.env».
    pub source: String,
    /// Какой это сервер: `mcp-clickhouse`, `postgres-mcp`, `dbhub`, `server-postgres`, `mcp-grafana`, `unknown`.
    pub flavor: String,
    /// Что добавлено для «только чтения» (имена флагов и переменных, без значений-секретов).
    pub added: Vec<String>,
    /// Предупреждения: запись включена владельцем, режим не проверить и т.п.
    pub notes: Vec<String>,
    /// Инструменты без карточки разрешения (только чтение).
    pub read_tools: Vec<String>,
    /// Определение по-прежнему лежит в общих `mcpServers` `~/.claude.json`: сервер виден всем проектам.
    #[serde(default)]
    pub global: bool,
    /// `stdio`, `http` или `sse`.
    #[serde(default)]
    pub transport: String,
    /// Программа stdio-сервера (полный путь, если нашлась; аргументы не показываются — в них бывают секреты).
    #[serde(default)]
    pub command: Option<String>,
}

/// Сервер из общих настроек Cursor или Claude Desktop, не похожий на сервер проекта: можно импортировать кнопкой.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offered {
    pub name: String,
    pub source: String,
    pub transport: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindState {
    /// Импортирован из настроек Claude.
    Imported,
    /// Запасной путь готов: учётные данные есть, программа установлена.
    Configured,
    /// В `<id>-prod-mcp.env` не заполнены переменные.
    NoCredentials,
    /// Не установлена программа сервера.
    NotInstalled,
    /// Запасной путь не поддерживается на этой ОС.
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KindStatus {
    pub kind: Kind,
    pub label: String,
    pub state: KindState,
    pub message: String,
    pub servers: Vec<ServerInfo>,
    /// Пустые переменные `<id>-prod-mcp.env` (имена).
    pub missing: Vec<String>,
    /// Команда установки, если программы нет.
    pub install: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    /// `DATA_DIR/mcp/<id>-prod.json`; `None` — серверов нет, флаг не передаётся.
    pub config_file: Option<String>,
    pub env_file: String,
    pub kinds: Vec<KindStatus>,
    /// Наши серверы, которые всё ещё в общих `mcpServers` `~/.claude.json` (видны всем проектам).
    pub global: Vec<String>,
    /// Ошибка последней синхронизации (запись файлов).
    pub error: Option<String>,
    /// Серверы общих настроек Cursor/Claude Desktop, которые не похожи на серверы проекта: «Импортировать».
    #[serde(default)]
    pub offered: Vec<Offered>,
    /// Прочитанные файлы настроек (пути, без содержимого).
    #[serde(default)]
    pub sources: Vec<String>,
    /// Входная оболочка: сняли ли окружение (`PATH`, ключи из `.zshrc`).
    #[serde(default)]
    pub login_shell: Option<String>,
}

/// Итог «Убрать из общего конфига Claude».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveGlobalResult {
    pub removed: Vec<String>,
    pub backup: String,
    pub status: McpStatus,
}
