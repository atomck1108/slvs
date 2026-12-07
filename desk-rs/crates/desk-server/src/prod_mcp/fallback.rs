use super::*;

// ---------- запасной путь ----------

pub(super) const ENV_TEMPLATE: &str = "# S.L.V.S.: учётные данные MCP-серверов прода проекта. Только для вас (0600), в git не кладите.
# Нужны только для серверов, которых не нашлось в настройках Claude (импорт главнее).
# Значения со спецсимволами берите в одинарные кавычки. Лучше read-only пользователи БД
# и сервис-аккаунт Grafana с ролью Viewer. После правки: «Импортировать из Cursor и Claude» в панели или перезапуск.

# ClickHouse (mcp-clickhouse, HTTP-интерфейс: 8443 с TLS, 8123 без)
PROD_CH_HOST=
PROD_CH_PORT=8443
PROD_CH_USER=
PROD_CH_PASSWORD=
PROD_CH_DATABASE=
PROD_CH_SECURE=true

# Postgres (DBHub): postgres://user:password@host:5432/db?sslmode=require
PROD_PG_DSN=

# Grafana (mcp-grafana): адрес и токен сервис-аккаунта
GRAFANA_URL=
GRAFANA_SERVICE_ACCOUNT_TOKEN=
";

pub(super) const WRAPPER: &str = r#"#!/bin/sh
# S.L.V.S.: запускает MCP-сервер прода с учётными данными из env-файла проекта.
# Секреты читаются здесь и уходят серверу только через окружение — не в аргументы и не в JSON.
# Аргументы: <env-файл> <вид> <программа> [аргументы программы...]
set -eu
ENV_FILE="$1"; KIND="$2"; shift 2
. "$ENV_FILE"
case "$KIND" in
  clickhouse)
    export CLICKHOUSE_HOST="$PROD_CH_HOST" CLICKHOUSE_USER="$PROD_CH_USER" CLICKHOUSE_PASSWORD="${PROD_CH_PASSWORD:-}"
    if [ -n "${PROD_CH_PORT:-}" ]; then export CLICKHOUSE_PORT="$PROD_CH_PORT"; fi
    if [ -n "${PROD_CH_DATABASE:-}" ]; then export CLICKHOUSE_DATABASE="$PROD_CH_DATABASE"; fi
    export CLICKHOUSE_SECURE="${PROD_CH_SECURE:-true}"
    export CLICKHOUSE_ALLOW_WRITE_ACCESS=false CLICKHOUSE_ALLOW_DROP=false CLICKHOUSE_MCP_QUERY_TIMEOUT=30 CHDB_ENABLED=false
    ;;
  postgres) export PROD_PG_DSN ;;
  grafana) export GRAFANA_URL GRAFANA_SERVICE_ACCOUNT_TOKEN ;;
  *) echo "неизвестный вид: $KIND" >&2; exit 2 ;;
esac
if ! command -v "$1" >/dev/null 2>&1; then
  echo "S.L.V.S.: не найдена программа $1 (PATH=$PATH)" >&2
  exit 127
fi
exec "$@"
"#;

/// DBHub: одна база, только чтение, не больше 1000 строк, 30 с на запрос. DSN — из окружения.
pub(super) const DBHUB_TOML: &str = r#"# S.L.V.S.: Postgres прода только для чтения. DSN приходит из окружения (env-файл проекта).
[[sources]]
id = "prod"
dsn = "${PROD_PG_DSN}"
query_timeout = 30
lazy = true

[[tools]]
name = "execute_sql"
source = "prod"
readonly = true
max_rows = 1000

[[tools]]
name = "search_objects"
source = "prod"

[[tools]]
name = "explain_sql"
source = "prod"
"#;

/// Имена переменных в шаблонах и проверках: `PROD_…` (префикс — [`crate::ext::PROD_ENV`]).
pub(super) fn env_names(text: &str) -> String {
    text.replace("PROD_", crate::ext::PROD_ENV)
}

pub(super) fn required(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Clickhouse => &["PROD_CH_HOST", "PROD_CH_USER"],
        Kind::Postgres => &["PROD_PG_DSN"],
        Kind::Grafana => &["GRAFANA_URL", "GRAFANA_SERVICE_ACCOUNT_TOKEN"],
        Kind::Other => &[],
    }
}

/// Какие переменные заполнены в env-файле (только имена: значения не возвращаются).
pub(super) fn filled_vars(path: &Path) -> HashSet<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return HashSet::new() };
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let l = l.strip_prefix("export ").unwrap_or(l);
            if l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
            (!v.is_empty()).then(|| k.trim().to_string())
        })
        .collect()
}

pub(super) fn install_hint(kind: Kind, paths: &McpPaths) -> String {
    match kind {
        Kind::Clickhouse => format!("uv tool install {CLICKHOUSE_PACKAGE}"),
        Kind::Postgres => format!(
            "npm install --prefix {} --omit=optional {DBHUB_PACKAGE} pg@8",
            tilde(paths, &paths.mcp_dir().join("dbhub"))
        ),
        Kind::Grafana => format!("GOBIN=~/.local/bin go install github.com/grafana/mcp-grafana/cmd/mcp-grafana@{GRAFANA_VERSION}"),
        Kind::Other => String::new(),
    }
}

/// Программа запасного пути и её аргументы; `None` — не установлена.
pub(super) fn fallback_program(kind: Kind, paths: &McpPaths) -> Option<Vec<String>> {
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    match kind {
        Kind::Clickhouse => paths.which("mcp-clickhouse").map(|p| vec![s(p)]),
        Kind::Postgres => {
            let bin = paths.dbhub_bin();
            bin.is_file().then(|| vec![s(bin), "--transport".into(), "stdio".into(), "--config".into(), s(paths.dbhub_toml())])
        }
        Kind::Grafana => paths.which("mcp-grafana").map(|p| {
            vec![s(p), "-t".into(), "stdio".into(), "--disable-write".into(), "--loki-guardrail-mode".into(), "enforce".into()]
        }),
        Kind::Other => None,
    }
}

pub(super) fn fallback_info(kind: Kind, env_file: &std::path::Path) -> ServerInfo {
    let (flavor, read, added): (&str, Vec<String>, Vec<&str>) = match kind {
        Kind::Clickhouse => (
            "mcp-clickhouse",
            strings(&["list_databases", "list_tables", "run_query"]),
            vec!["CLICKHOUSE_ALLOW_WRITE_ACCESS=false", "CLICKHOUSE_ALLOW_DROP=false", "CLICKHOUSE_MCP_QUERY_TIMEOUT=30"],
        ),
        Kind::Postgres => ("dbhub", strings(&["execute_sql", "search_objects", "explain_sql"]), vec!["readonly = true", "max_rows = 1000", "query_timeout = 30"]),
        Kind::Grafana => ("mcp-grafana", strings(GRAFANA_READ), vec!["--disable-write", "--loki-guardrail-mode enforce"]),
        Kind::Other => ("other", vec![], vec![]),
    };
    ServerInfo {
        name: kind.fallback_name(),
        kind,
        origin: Origin::EnvFile,
        source: env_file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        flavor: flavor.into(),
        added: added.into_iter().map(String::from).collect(),
        notes: vec![],
        read_tools: read,
        global: false,
        transport: "stdio".into(),
        command: None,
    }
}

// ---------- запись файлов ----------

/// Пишет файл с правами 0600 (и чинит права уже существующего).
pub(super) use crate::util::write_atomic_private as write_private;

pub(super) fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

pub(super) fn global_names(paths: &McpPaths) -> HashSet<String> {
    read_json(&paths.claude_json).map(|c| servers_in(&c).into_iter().map(|(n, _)| n).collect()).unwrap_or_default()
}
