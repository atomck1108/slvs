use super::*;

// ---------- поиск определений ----------

/// Найденное определение сервера (уже в формате Claude Code).
#[derive(Debug, Clone)]
pub(super) struct Found {
    pub(super) name: String,
    pub(super) def: Value,
    pub(super) kind: Kind,
    pub(super) source: String,
    /// Заметки приведения (`cursor.rs`): убранные ключи, ненайденные переменные.
    pub(super) notes: Vec<String>,
}

pub(super) fn haystack(name: &str, def: &Value) -> String {
    let mut parts = vec![name.to_string()];
    for key in ["command", "url"] {
        if let Some(s) = def.get(key).and_then(Value::as_str) {
            parts.push(s.to_string());
        }
    }
    if let Some(args) = def.get("args").and_then(Value::as_array) {
        parts.extend(args.iter().filter_map(Value::as_str).map(String::from));
    }
    parts.join(" ").to_lowercase()
}

/// Схема первого DSN-подобного значения (`scheme://…`) в env или аргументах сервера.
fn dsn_scheme(def: &Value) -> Option<String> {
    let mut values: Vec<String> = def.get("env").and_then(Value::as_object).map(|m| m.values().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    if let Some(args) = def.get("args").and_then(Value::as_array) {
        values.extend(args.iter().filter_map(Value::as_str).map(|a| a.split_once('=').map(|(_, v)| v.to_string()).unwrap_or_else(|| a.to_string())));
    }
    values.iter().find_map(|v| {
        let (scheme, rest) = v.trim().split_once("://")?;
        (!rest.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '+')).then(|| {
            let sc = scheme.to_ascii_lowercase();
            if sc == "postgresql" { "postgres".to_string() } else { sc }
        })
    })
}

fn env_keys(def: &Value) -> Vec<String> {
    def.get("env").and_then(Value::as_object).map(|m| m.keys().map(|k| k.to_uppercase()).collect()).unwrap_or_default()
}

/// Слова, по которым сервер считается сервером прода (кроме ClickHouse, Postgres, Grafana).
const PROD_WORDS: &[&str] =
    &["redmine", "gitlab", "sentry", "redis", "rabbitmq", "mongo", "mongodb", "kafka", "elasticsearch", "opensearch", "mysql", "prometheus", "loki"];

pub(super) fn other_flavor(name: &str, def: &Value) -> Option<&'static str> {
    let hay = haystack(name, def);
    let keys = env_keys(def);
    let tokens: Vec<&str> = hay.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    crate::ext::PROD_WORDS.iter().chain(PROD_WORDS).copied().find(|w| tokens.contains(w) || hay.contains(&format!("{w}-mcp")) || hay.contains(&format!("mcp-{w}")) || keys.iter().any(|k| k.starts_with(&format!("{}_", w.to_uppercase()))))
}

/// Для чего сервер: по имени, команде, аргументам, URL и именам переменных окружения.
pub(super) fn classify(name: &str, def: &Value) -> Option<Kind> {
    let hay = haystack(name, def);
    let keys = env_keys(def);
    let tokens: Vec<&str> = hay.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    if hay.contains("clickhouse") || keys.iter().any(|k| k.starts_with("CLICKHOUSE_")) {
        return Some(Kind::Clickhouse);
    }
    if hay.contains("grafana") || keys.iter().any(|k| k.starts_with("GRAFANA_")) {
        return Some(Kind::Grafana);
    }
    // DBHub (bytebase) — универсальный сервер баз: какая база, видно по схеме DSN в env или
    // аргументах (`postgres://…`). Значения только сравниваются, никуда не пишутся.
    if hay.contains("dbhub") {
        return match dsn_scheme(def).as_deref() {
            Some("mysql" | "mariadb" | "sqlserver" | "mssql" | "sqlite" | "oracle") => other_flavor(name, def).map(|_| Kind::Other).or(Some(Kind::Other)),
            _ => Some(Kind::Postgres),
        };
    }
    if hay.contains("postgres")
        || hay.contains("pgsql")
        || tokens.iter().any(|t| *t == "pg" || *t == "psql")
        || keys.iter().any(|k| k.starts_with("PG") || k.contains("POSTGRES"))
    {
        return Some(Kind::Postgres);
    }
    other_flavor(name, def).map(|_| Kind::Other)
}

pub(super) fn servers_in(v: &Value) -> Vec<(String, Value)> {
    cursor::servers_of(v)
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

pub(super) fn tilde(paths: &McpPaths, p: &Path) -> String {
    match p.strip_prefix(&paths.home) {
        Ok(rest) if !paths.home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

/// Что брать из источника.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Policy {
    /// Всё (`.cursor/mcp.json` в папках проекта).
    All,
    /// Только похожее на серверы проекта.
    Relevant,
    /// Похожее на серверы проекта, остальное — предложить в окне «MCP».
    RelevantOrOffer,
}

/// Определение из файла настроек, уже приведённое (`cursor::normalize`).
#[derive(Debug, Clone)]
struct Entry {
    pub(super) name: String,
    pub(super) def: Value,
    pub(super) notes: Vec<String>,
    pub(super) source: String,
    policy: Policy,
    /// Из настроек папок проекта (`.cursor/mcp.json`, `.mcp.json`, `projects[папка]` в `~/.claude.json`).
    pub(super) local: bool,
}

/// Все определения по порядку важности (повторы имён остаются — решает [`scan`]) и прочитанные файлы.
fn collect(paths: &McpPaths) -> (Vec<Entry>, Vec<String>) {
    let mut out = Vec::new();
    let mut read = Vec::new();
    let lookup = |k: &str| paths.vars.get(k);
    let dirs = paths.own_dirs();
    let add = |source: String, workspace: Option<&Path>, list: Vec<(String, Value)>, policy: Policy, out: &mut Vec<Entry>| {
        let ctx = cursor::Ctx { home: &paths.home, workspace, lookup: &lookup };
        let local = workspace.is_some_and(|w| dirs.iter().any(|d| w.starts_with(d)));
        for (name, raw) in list {
            if let Some(n) = cursor::normalize(&raw, &ctx) {
                out.push(Entry { name, def: n.def, notes: n.notes, source: source.clone(), policy, local });
            }
        }
    };
    // 1. Cursor в папках проекта: там настроено именно для него — берём всё.
    for d in &dirs {
        let f = d.join(".cursor/mcp.json");
        if let Some(v) = cursor::read_lenient(&f) {
            read.push(tilde(paths, &f));
            add(format!("Cursor {}", tilde(paths, &f)), Some(d), servers_in(&v), Policy::All, &mut out);
        }
    }
    // 2. Общий Cursor.
    for f in &paths.cursor_global {
        if let Some(v) = cursor::read_lenient(f) {
            read.push(tilde(paths, f));
            add(format!("Cursor {}", tilde(paths, f)), None, servers_in(&v), Policy::RelevantOrOffer, &mut out);
        }
    }
    // 3. Claude Code: общий, проекты (сначала этот), `.mcp.json` в папках проекта.
    let claude_label = tilde(paths, &paths.claude_json);
    let claude = read_json(&paths.claude_json);
    if let Some(c) = &claude {
        read.push(claude_label.clone());
        add(format!("{claude_label} (общий)"), None, servers_in(c), Policy::Relevant, &mut out);
    }
    let is_ours = |p: &Path| dirs.iter().any(|d| p.starts_with(d));
    if let Some(projects) = claude.as_ref().and_then(|c| c.get("projects")).and_then(Value::as_object) {
        let (mut ours, mut rest): (Vec<_>, Vec<_>) = projects.iter().partition(|(p, _)| is_ours(Path::new(p)));
        ours.sort_by(|a, b| a.0.cmp(b.0));
        rest.sort_by(|a, b| a.0.cmp(b.0));
        for (path, v) in ours.into_iter().chain(rest) {
            let ws = Path::new(path);
            add(format!("{claude_label} (проект {})", tilde(paths, ws)), Some(ws), servers_in(v), Policy::Relevant, &mut out);
        }
    }
    for d in &dirs {
        let f = d.join(".mcp.json");
        if let Some(v) = read_json(&f) {
            read.push(tilde(paths, &f));
            add(tilde(paths, &f), Some(d), servers_in(&v), Policy::Relevant, &mut out);
        }
    }
    // 4. Claude Desktop.
    for f in &paths.desktop_configs {
        if let Some(v) = read_json(f) {
            read.push(tilde(paths, f));
            add("Claude Desktop".into(), None, servers_in(&v), Policy::RelevantOrOffer, &mut out);
        }
    }
    (out, read)
}

/// Определение из настроек Cursor или Claude для MCP проекта (`project_mcp/`).
#[derive(Debug, Clone)]
pub struct Candidate {
    pub name: String,
    /// Уже в формате Claude Code, подстановки раскрыты.
    pub def: Value,
    pub source: String,
    pub notes: Vec<String>,
    /// Из Cursor (иначе — Claude Code или Claude Desktop).
    pub cursor: bool,
    /// Из настроек папок проекта, а не общих.
    pub local: bool,
}

/// Все определения Cursor и Claude по порядку важности для папок проекта `dirs` (повторы имён остаются).
pub fn candidates(paths: &McpPaths, dirs: &[PathBuf]) -> Vec<Candidate> {
    let mut p = paths.clone();
    p.project_dirs = dirs.to_vec();
    p.repos_root = None;
    collect(&p)
        .0
        .into_iter()
        .map(|e| Candidate { cursor: e.source.starts_with("Cursor"), name: e.name, def: e.def, source: e.source, notes: e.notes, local: e.local })
        .collect()
}

/// Правила «только чтения» известных серверов (ClickHouse, Postgres, Grafana): определение с добавленными
/// флагами, инструменты без карточки и что добавлено. `None` — сервер не из известных.
pub fn known_flavor(name: &str, def: &Value) -> Option<(Value, Vec<String>, Vec<String>)> {
    let kind = classify(name, def).filter(|k| *k != Kind::Other)?;
    let (d, info) = harden(&Found { name: name.into(), def: def.clone(), kind, source: String::new(), notes: vec![] });
    Some((d, info.read_tools, info.added))
}

/// Имя сервера в именах инструментов Claude Code (`mcp__<имя>__<инструмент>`).
pub fn tool_prefix(name: &str) -> String {
    format!("mcp__{}__", tool_server_name(name))
}

pub(super) fn transport_of(def: &Value) -> String {
    if def.get("command").is_some() {
        "stdio".into()
    } else {
        def.get("type").and_then(Value::as_str).unwrap_or("http").to_string()
    }
}

/// Что импортировать (одно имя — первое найденное) и что предложить. `extra` — выбранные кнопкой.
pub(super) fn scan(paths: &McpPaths, extra: &HashSet<String>) -> (Vec<Found>, Vec<Offered>, Vec<String>) {
    let (entries, read) = collect(paths);
    let mut out: Vec<Found> = Vec::new();
    let mut offered: Vec<Offered> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for e in entries {
        let kind = classify(&e.name, &e.def).or_else(|| (e.policy == Policy::All || extra.contains(&e.name)).then_some(Kind::Other));
        let Some(kind) = kind else {
            if e.policy == Policy::RelevantOrOffer && !offered.iter().any(|o| o.name == e.name) {
                offered.push(Offered { name: e.name.clone(), source: e.source.clone(), transport: transport_of(&e.def) });
            }
            continue;
        };
        if seen.insert(e.name.clone()) {
            out.push(Found { name: e.name, def: e.def, kind, source: e.source, notes: e.notes });
        }
    }
    offered.retain(|o| !seen.contains(&o.name));
    (out, offered, read)
}

/// Ключ и адрес Redmine из env (или заголовков, аргументов) MCP-сервера Redmine в настройках Cursor и Claude.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RedmineFromMcp {
    /// (значение, источник: «env MCP-сервера «имя» (файл)»).
    pub key: Option<(String, String)>,
    pub url: Option<(String, String)>,
}

const REDMINE_KEY_VARS: &[&str] = &["REDMINE_API_KEY", "REDMINE_KEY", "REDMINE_TOKEN", "REDMINE_API_TOKEN", "REDMINE_APIKEY"];
const REDMINE_URL_VARS: &[&str] = &["REDMINE_URL", "REDMINE_BASE_URL", "REDMINE_HOST", "REDMINE_DOMAIN", "REDMINE_SERVER", "REDMINE_ENDPOINT"];

pub fn redmine_from_mcp(paths: &McpPaths) -> Option<RedmineFromMcp> {
    let (entries, _) = collect(paths);
    let usable = |v: &str| !v.trim().is_empty() && !v.contains("${");
    let mut found = RedmineFromMcp::default();
    for e in entries.iter().filter(|e| haystack(&e.name, &e.def).contains("redmine")) {
        let label = format!("env MCP-сервера «{}» ({})", e.name, e.source);
        let env = e.def.get("env").and_then(Value::as_object);
        let from_env = |names: &[&str]| -> Option<String> {
            let env = env?;
            names.iter().find_map(|n| env.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).and_then(|(_, v)| v.as_str()).filter(|v| usable(v)).map(String::from))
        };
        let args = args_of(&e.def);
        let from_args = |flags: &[&str]| -> Option<String> {
            args.iter().enumerate().find_map(|(i, a)| {
                flags.iter().find_map(|f| {
                    a.strip_prefix(&format!("{f}=")).map(String::from).or_else(|| (a == f).then(|| args.get(i + 1).cloned()).flatten())
                })
            }).filter(|v| usable(v))
        };
        let header = e.def.get("headers").and_then(Value::as_object).and_then(|h| {
            h.iter().find(|(k, _)| k.eq_ignore_ascii_case("X-Redmine-API-Key")).and_then(|(_, v)| v.as_str()).filter(|v| usable(v)).map(String::from)
        });
        if found.key.is_none() {
            if let Some(k) = from_env(REDMINE_KEY_VARS).or_else(|| from_args(&["--api-key", "--redmine-api-key", "--key"])).or(header) {
                found.key = Some((k, label.clone()));
                found.url = None;
            }
        }
        if found.url.is_none() {
            let url = from_env(REDMINE_URL_VARS).or_else(|| from_args(&["--url", "--redmine-url", "--host"]));
            if let Some(u) = url {
                let u = if u.contains("://") { u } else { format!("https://{u}") };
                found.url = Some((u, label.clone()));
            }
        }
        if found.key.is_some() && found.url.is_some() {
            break;
        }
    }
    (found.key.is_some() || found.url.is_some()).then_some(found)
}
