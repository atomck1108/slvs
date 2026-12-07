//! MCP только тем задачам, которым они нужны.
//!
//! Каждый подключённый MCP-сервер кладёт описания своих инструментов в каждый запрос сессии. Агенту
//! задачи про вёрстку не нужны ClickHouse, Grafana и поиск в интернете — это сотни и тысячи токенов
//! на каждом ходе. Здесь:
//! * **цена** — сколько токенов описаний инструментов у каждого сервера ([`estimate_tools`]): свои
//!   серверы (`slvs` доски, `web`) считаются по их описаниям, серверы прода и проекта — по ответу
//!   `tools/list` при проверке («Проверить» в окне MCP или «Измерить» в настройках, [`record`]);
//! * **выбор на задачу** ([`pick`]) — поле задачи `mcp` (список серверов, `auto` или `all`, задаёт
//!   куратор в `create_task`); «авто» смотрит в заголовок, описание, критерии и задачу Redmine
//!   (БД/SQL/ClickHouse → базы, Grafana/метрики → Grafana, интернет/документация → `web`, имя сервера
//!   проекта → он). Всегда подключены MCP доски `slvs` (в нём и задача Redmine), серверы с флагом
//!   «всегда» и сервер Redmine у проектов с Redmine;
//! * **набор не меняется до конца сессии** ([`apply_task`]): он запоминается в задаче (`mcpSet`) и
//!   при `--resume` берётся тот же — иначе инструменты в начале запроса менялись бы и кэш промпта
//!   пропадал. Меняет набор только одобренный куратором `request_mcp` (перезапуск между ходами).
//!
//! Настройки — в записи проекта (`projects.json`, действуют на лету): `mcpPerTask: "auto" | "all"`
//! (нет ключа — `all`, как было; новым проектам — `auto`), `mcpAlways: [имена]`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail};
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::Desk;

use super::store::Task;
use super::{Caller, Role};

/// Ключи записи проекта, которые читаются на лету.
pub const LIVE_KEYS: [&str; 2] = ["mcpPerTask", "mcpAlways"];
pub const AUTO: &str = "auto";
pub const ALL: &str = "all";
/// Сервер доски (всегда): инструменты доски, файлы владельцу, задача Redmine.
pub const BOARD: &str = "slvs";
/// Пока сервер не измерен, но число инструментов известно — столько токенов на инструмент (оценка).
const AVG_TOOL_TOKENS: u32 = 250;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    /// `mcpPerTask: "auto"` — серверы по задаче; иначе всем задачам все.
    pub per_task: bool,
    /// `mcpAlways`: серверы, которые подключаются каждой задаче.
    pub always: Vec<String>,
}

impl Settings {
    pub fn from_entry(v: &Value) -> Settings {
        Settings {
            per_task: v.get("mcpPerTask").and_then(Value::as_str) == Some(AUTO),
            always: v.get("mcpAlways").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default(),
        }
    }
}

pub fn settings(data_dir: &Path, pid: &str) -> Settings {
    crate::project_store::stored_project(data_dir, pid)
        .map(|p| Settings::from_entry(&p))
        .unwrap_or_default()
}

/// Откуда сервер: MCP прода, свои серверы проекта, поиск в интернете панели.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Prod,
    Project,
    Web,
}

/// Подключаемый (необязательный) сервер проекта.
#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub name: String,
    pub group: Group,
    /// `clickhouse`, `postgres`, `grafana`, `web`, `redmine`, `other` — по нему «авто» ищет слова.
    pub kind: &'static str,
    /// Файл `--mcp-config`, где он лежит.
    pub file: String,
}

/// Вид сервера по имени (и виду MCP прода, если известен).
pub fn kind_of(name: &str) -> &'static str {
    let n = name.to_lowercase();
    if n.contains("clickhouse") || n == "ch" {
        "clickhouse"
    } else if n.contains("postgres") || n.contains("pg") || n.contains("dbhub") {
        "postgres"
    } else if n.contains("grafana") {
        "grafana"
    } else if n.contains("redmine") {
        "redmine"
    } else if n == "web" {
        "web"
    } else {
        "other"
    }
}

/// Подключаемые серверы проекта: прод, проект, интернет (порядок — как в настройке сессии).
pub fn catalog(desk: &Desk, pid: &str) -> Vec<Server> {
    let mut out = Vec::new();
    if let Some(m) = desk.prod_mcp.get(pid) {
        let st = m.status();
        if let Some(file) = st.config_file.clone() {
            for k in &st.kinds {
                for s in &k.servers {
                    let kind = match s.kind {
                        crate::prod_mcp::Kind::Clickhouse => "clickhouse",
                        crate::prod_mcp::Kind::Postgres => "postgres",
                        crate::prod_mcp::Kind::Grafana => "grafana",
                        crate::prod_mcp::Kind::Other => kind_of(&s.name),
                    };
                    out.push(Server { name: s.name.clone(), group: Group::Prod, kind, file: file.clone() });
                }
            }
        }
    }
    if let Ok(Some(run)) = desk.project_mcp.run_config(pid) {
        for name in &run.servers {
            if !out.iter().any(|s| s.name == *name) {
                out.push(Server { name: name.clone(), group: Group::Project, kind: kind_of(name), file: run.file.clone() });
            }
        }
    }
    if desk.web_mcp.enabled() {
        out.push(Server { name: "web".into(), group: Group::Web, kind: "web", file: desk.web_mcp.config_file().to_string_lossy().into_owned() });
    }
    out
}

/// Слова (начала слов) и фразы, по которым «авто» подключает сервер этого вида.
fn keywords(kind: &str) -> &'static [&'static str] {
    match kind {
        "clickhouse" => &["clickhouse", "кликхаус", "sql", "бд", "базе данных", "базы данных", "база данных", "баз данных", "в базе", "из базы", "таблиц", "select", "database", "аналитик", "событи"],
        "postgres" => &["postgres", "постгрес", "psql", "pg_", "sql", "бд", "базе данных", "базы данных", "база данных", "баз данных", "в базе", "из базы", "таблиц", "select", "миграци", "database"],
        "grafana" => &["grafana", "графан", "дашборд", "dashboard", "метрик", "алерт", "alert", "prometheus", "loki", "логи прода", "график"],
        "web" => &[
            "интернет", "в сети", "загугл", "гугл", "google", "поищи", "найди в", "веб-поиск", "web search", "документаци", "research", "исследуй", "исследова", "изучи", "сайт", "статья",
            "статьи", "fetch_url", "web_search", "changelog", "release notes", "stackoverflow",
        ],
        "redmine" => &["redmine", "редмайн"],
        _ => &[],
    }
}

/// Текст в слова (буквы и цифры, нижний регистр) и он же через пробел — для фраз.
fn words(text: &str) -> (Vec<String>, String) {
    let lower = text.to_lowercase();
    let w: Vec<String> = lower.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|s| !s.is_empty()).map(String::from).collect();
    let joined = format!(" {} ", w.join(" "));
    (w, joined)
}

fn hit(words: &[String], joined: &str, key: &str) -> bool {
    let (kw, kj) = self::words(key);
    if kw.len() > 1 {
        // Фраза: подряд идущие слова (последнее — началом слова).
        return joined.contains(kj.trim_end());
    }
    // Короткие (`бд`, `sql`) — словом целиком, иначе «бдительно» было бы базой; длинные — началом слова.
    kw.first().is_some_and(|k| words.iter().any(|w| if k.chars().count() <= 3 { w == k } else { w.starts_with(k.as_str()) }))
}

/// Сервер нужен задаче с таким текстом? Слова его вида или его имя.
pub fn wanted(text: &str, s: &Server) -> bool {
    let (w, j) = words(text);
    if keywords(s.kind).iter().any(|k| hit(&w, &j, k)) {
        return true;
    }
    // Имя сервера (`sentry`, `gitlab-prod`) — целиком или его части от 4 букв.
    let name = s.name.to_lowercase();
    hit(&w, &j, &name) || name.split(|c: char| !c.is_alphanumeric()).filter(|p| p.chars().count() >= 4).any(|p| hit(&w, &j, p))
}

/// Набор серверов задачи. `requested` — поле задачи `mcp`: пусто или `auto` — по тексту, `all` — все,
/// имена — они (вместе с `auto` — и то и другое). Плюс «всегда» и Redmine у проектов с Redmine.
pub fn pick(text: &str, servers: &[Server], requested: &[String], always: &[String], redmine: bool) -> Vec<String> {
    let req: Vec<String> = requested.iter().map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
    let all = req.iter().any(|r| r.eq_ignore_ascii_case(ALL));
    let auto = req.is_empty() || req.iter().any(|r| r.eq_ignore_ascii_case(AUTO));
    servers
        .iter()
        .filter(|s| {
            all || req.contains(&s.name) || always.contains(&s.name) || (redmine && s.kind == "redmine") || (auto && wanted(text, s))
        })
        .map(|s| s.name.clone())
        .collect()
}

/// Оставить в настройке сессии только серверы `keep` из `servers`: файлы, где выбраны все, — как есть;
/// где ни одного — не передаются; где часть — копия только с ними (`out_dir/<tag>-<имя файла>`).
/// Инструменты и строки промпта отключённых серверов убираются. Возвращает отключённые.
pub fn restrict(setup: &mut crate::claude_api::SessionSetup, servers: &[Server], keep: &[String], out_dir: &Path, tag: &str) -> Vec<String> {
    let dropped: Vec<String> = servers.iter().filter(|s| !keep.contains(&s.name)).map(|s| s.name.clone()).collect();
    if dropped.is_empty() {
        return dropped;
    }
    let mut files: Vec<&str> = servers.iter().map(|s| s.file.as_str()).collect();
    files.dedup();
    for file in files {
        let Some(pos) = setup.mcp_configs.iter().position(|f| f == file) else { continue };
        let names: Vec<&str> = servers.iter().filter(|s| s.file == file).map(|s| s.name.as_str()).collect();
        let kept: Vec<&str> = names.iter().copied().filter(|n| keep.iter().any(|k| k == n)).collect();
        if kept.len() == names.len() {
            continue;
        }
        if kept.is_empty() {
            setup.mcp_configs.remove(pos);
            continue;
        }
        let Some(mut v) = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { continue };
        if let Some(m) = v.get_mut("mcpServers").and_then(Value::as_object_mut) {
            m.retain(|k, _| !names.contains(&k.as_str()) || kept.contains(&k.as_str()));
        }
        let stem = Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "mcp.json".into());
        let out = out_dir.join(format!("{}-{stem}", crate::uploads::safe_segment(tag)));
        match crate::project_store::write_atomic_private(&out, serde_json::to_string_pretty(&v).unwrap_or_default()) {
            Ok(()) => setup.mcp_configs[pos] = out.to_string_lossy().into_owned(),
            Err(e) => tracing::warn!("MCP задачи: не записать {}: {e}", out.display()),
        }
    }
    let prefixes: Vec<String> = dropped.iter().map(|n| crate::prod_mcp::tool_prefix(n)).collect();
    setup.allowed_tools.retain(|t| !prefixes.iter().any(|p| t.starts_with(p.as_str())));
    // Строки промпта групп, от которых не осталось ни одного сервера.
    let gone = |g: Group| servers.iter().filter(|s| s.group == g).all(|s| dropped.contains(&s.name));
    let mut lines: Vec<&str> = vec![];
    if gone(Group::Prod) {
        lines.push("MCP-серверы прода:");
    }
    if gone(Group::Project) {
        lines.push("MCP проекта:");
    }
    if gone(Group::Web) {
        lines.push("Поиск в интернете: mcp__web__");
    }
    if !lines.is_empty() {
        setup.append = setup.append.lines().filter(|l| !lines.iter().any(|p| l.starts_with(p))).collect::<Vec<_>>().join("\n");
    }
    dropped
}

// ---------- цена в токенах ----------

/// Токены описаний инструментов в запросе: ~4 байта UTF-8 на токен (у кириллицы с запасом) и
/// немного на обёртку каждого инструмента (имя `mcp__сервер__…`).
pub fn estimate_tools(tools: &[Value]) -> u32 {
    tools.iter().map(|t| (serde_json::to_string(t).map(|s| s.len()).unwrap_or(0) as u32).div_ceil(4) + 8).sum()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub tokens: u32,
    pub tools: usize,
    pub at: String,
}

fn tokens_file(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join("tokens.json")
}

type Book = BTreeMap<String, BTreeMap<String, Measured>>;

fn load_book(data_dir: &Path) -> Book {
    std::fs::read_to_string(tokens_file(data_dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Итоги проверки серверов (`tools/list`) — в книгу цен проекта.
pub fn record(data_dir: &Path, pid: &str, results: &[crate::prod_mcp::probe::ProbeResult]) {
    let ok: Vec<_> = results.iter().filter(|r| r.ok && r.tool_tokens.is_some()).collect();
    if ok.is_empty() {
        return;
    }
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = load_book(data_dir);
    let p = book.entry(pid.to_string()).or_default();
    for r in ok {
        p.insert(r.name.clone(), Measured { tokens: r.tool_tokens.unwrap_or(0), tools: r.tools.unwrap_or(0), at: crate::util::iso_now() });
    }
    if let Err(e) = crate::project_store::write_atomic_private(&tokens_file(data_dir), serde_json::to_string_pretty(&book).unwrap_or_default()) {
        tracing::warn!("цена MCP: не записать: {e}");
    }
}

/// Цена сервера доски `slvs` у агента задачи (его инструменты считаются по описаниям).
pub fn board_tokens(redmine: bool) -> u32 {
    let mut tools = super::mcp::task_tools();
    if redmine {
        tools.push(crate::redmine_brief::tool());
    }
    estimate_tools(&tools)
}

/// Цена сервера: (токены, измерено ли, инструментов).
fn cost(desk: &Desk, pid: &str, book: &Book, s: &Server) -> (Option<u32>, bool, Option<usize>) {
    if s.group == Group::Web {
        let t = crate::web_mcp::WebMcp::tools();
        return (Some(estimate_tools(&t)), true, Some(t.len()));
    }
    if let Some(m) = book.get(pid).and_then(|p| p.get(&s.name)) {
        return (Some(m.tokens), true, Some(m.tools));
    }
    // Число инструментов из прежней проверки сервера проекта — оценка.
    let n = (s.group == Group::Project).then(|| desk.project_mcp.list(pid, &[], false)).and_then(|l| l.servers.into_iter().find(|v| v.name == s.name)).and_then(|v| v.tools);
    (n.map(|n| n as u32 * AVG_TOOL_TOKENS), false, n)
}

/// Токены набора (для журнала задачи): неизмеренные считаются нулём.
fn sum_tokens(desk: &Desk, pid: &str, servers: &[Server], names: &[String]) -> u32 {
    let book = load_book(&desk.paths.data_dir);
    servers.iter().filter(|s| names.contains(&s.name)).filter_map(|s| cost(desk, pid, &book, s).0).sum()
}

/// Окно настроек: режим, серверы с ценой и флагом «всегда».
pub fn view(desk: &Desk, pid: &str) -> Value {
    let st = settings(&desk.paths.data_dir, pid);
    let book = load_book(&desk.paths.data_dir);
    let redmine = crate::redmine_brief::enabled(desk, pid);
    let servers: Vec<Value> = catalog(desk, pid)
        .iter()
        .map(|s| {
            let (tokens, measured, tools) = cost(desk, pid, &book, s);
            json!({
                "name": s.name, "group": s.group, "kind": s.kind, "tokens": tokens, "measured": measured, "tools": tools,
                "measuredAt": book.get(pid).and_then(|p| p.get(&s.name)).map(|m| m.at.clone()),
                "always": st.always.contains(&s.name), "redmine": redmine && s.kind == "redmine",
            })
        })
        .collect();
    let total: u32 = servers.iter().filter_map(|s| s["tokens"].as_u64()).sum::<u64>() as u32;
    json!({
        "mode": if st.per_task { AUTO } else { ALL },
        "board": { "name": BOARD, "tokens": board_tokens(redmine) + super::code_graph_desk::extra_tokens(desk, pid) },
        "servers": servers,
        "total": total,
    })
}

// ---------- сессия задачи ----------

/// Набор MCP задачи для её сессии; `None` — проект без выбора (`all`): настройка не меняется.
/// `text` — заголовок, описание, критерии и задача Redmine. Набор продолжаемой сессии (`--resume`) —
/// прежний (запомнен в задаче), плюс одобренные `request_mcp`.
pub fn apply_task(desk: &Desk, pid: &str, task: &Task, text: &str, setup: &mut crate::claude_api::SessionSetup) -> Option<Vec<String>> {
    let st = settings(&desk.paths.data_dir, pid);
    if !st.per_task {
        return None;
    }
    let servers = catalog(desk, pid);
    let fresh = task.sdk_session_id.is_none() || task.mcp_set.is_none();
    let mut set = match (&task.mcp_set, fresh) {
        (Some(s), false) => s.clone(),
        _ => pick(text, &servers, &task.mcp, &st.always, crate::redmine_brief::enabled(desk, pid)),
    };
    for g in &task.mcp_granted {
        if !set.contains(g) {
            set.push(g.clone());
        }
    }
    let dir = desk.board.data_dir().join("board-mcp");
    let dropped = restrict(setup, &servers, &set, &dir, &format!("{pid}-{}", task.id));
    if !servers.is_empty() {
        let on = if set.is_empty() { "только доска".to_string() } else { set.join(", ") };
        let off = if dropped.is_empty() { String::new() } else { format!(" Не подключены (чтобы не тратить контекст): {}.", dropped.join(", ")) };
        let line = format!("MCP этой задачи: {BOARD}, {on}.{off} Нужен другой сервер — request_mcp(name, why): куратор решит, сессия перезапустится между ходами с тем же разговором.");
        setup.append = if setup.append.is_empty() { line } else { format!("{}\n{line}", setup.append) };
    }
    if fresh || task.mcp_set.as_ref() != Some(&set) {
        let saved = sum_tokens(desk, pid, &servers, &dropped);
        desk.board.log(pid, &task.id, "mcp", &format!("MCP задачи: {}; отключены: {} (~{saved} токенов на запрос меньше)", if set.is_empty() { "—".into() } else { set.join(", ") }, if dropped.is_empty() { "—".into() } else { dropped.join(", ") }));
    }
    let keep = set.clone();
    let _ = desk.board.update_task(pid, &task.id, |t| t.mcp_set = Some(keep));
    Some(set)
}

// ---------- request_mcp и grant_mcp ----------

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": props, "required": required } })
}

/// Инструмент агента задачи.
pub fn task_tools() -> Vec<Value> {
    vec![tool(
        "request_mcp",
        "Request an MCP server missing from this session (the list is in the «MCP этой задачи» line). The curator decides; if approved, the session restarts between turns with the same conversation.",
        json!({ "name": { "type": "string", "description": "server name" }, "why": { "type": "string", "description": "why the task needs it" } }),
        &["name", "why"],
    )]
}

/// Инструмент куратора.
pub fn curator_tools() -> Vec<Value> {
    vec![tool(
        "grant_mcp",
        "Answer an agent's request_mcp: grant the server (the agent restarts between turns with the same conversation and the server) or deny: true — refuse (reason goes to the agent).",
        json!({ "task_id": { "type": "string", "description": "task id or its number" }, "name": { "type": "string", "description": "server name" }, "deny": { "type": "boolean" }, "reason": { "type": "string" } }),
        &["task_id", "name"],
    )]
}

fn arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Вызов `request_mcp` / `grant_mcp`; `None` — инструмент не отсюда.
pub async fn tool_call(desk: &Arc<Desk>, caller: &Caller, name: &str, a: &Value) -> Option<anyhow::Result<Value>> {
    let pid = caller.project.as_str();
    match (&caller.role, name) {
        (Role::Task(me), "request_mcp") => Some(request(desk, pid, me, a).await),
        (Role::Curator, "grant_mcp") => Some(grant(desk, pid, a).await),
        _ => None,
    }
}

async fn request(desk: &Arc<Desk>, pid: &str, me: &str, a: &Value) -> anyhow::Result<Value> {
    let name = arg(a, "name").ok_or_else(|| anyhow!("Нужен параметр name"))?;
    let why = arg(a, "why").unwrap_or("");
    let servers = catalog(desk, pid);
    if !servers.iter().any(|s| s.name == name) {
        bail!("Сервера «{name}» у проекта нет. Есть: {}", servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "));
    }
    let t = desk.board.task(pid, me)?;
    if t.mcp_set.as_ref().is_none_or(|s| s.iter().any(|x| x == name)) {
        return Ok(json!({ "ok": true, "note": format!("Сервер «{name}» уже подключён этой сессии.") }));
    }
    desk.board.log(pid, me, "mcp", &format!("просит MCP «{name}»: {why}"));
    let number = t.number;
    super::session::curator_note(
        desk,
        pid,
        me,
        &format!("агент просит MCP-сервер «{name}»: {why}. Дать — grant_mcp(task_id: \"{me}\", name: \"{name}\"); отказать — grant_mcp(…, deny: true, reason). (#{number})"),
        true,
    )
    .await;
    Ok(json!({ "ok": true, "note": "Запрос у куратора. Ответ придёт сообщением; при одобрении сессия перезапустится между ходами с тем же разговором — продолжай пока без сервера." }))
}

async fn grant(desk: &Arc<Desk>, pid: &str, a: &Value) -> anyhow::Result<Value> {
    let id = arg(a, "task_id").ok_or_else(|| anyhow!("Нужен параметр task_id"))?;
    let id = desk.board.get(pid).resolve(id).map(|t| t.id.clone()).ok_or_else(|| anyhow!("Задачи {id} нет на доске"))?;
    let name = arg(a, "name").ok_or_else(|| anyhow!("Нужен параметр name"))?.to_string();
    if a.get("deny").and_then(Value::as_bool).unwrap_or(false) {
        let why = arg(a, "reason").unwrap_or("куратор решил обойтись без него");
        desk.board.log(pid, &id, "mcp", &format!("MCP «{name}» не дан: {why}"));
        super::engine::send_to_task(desk, pid, &id, &format!("[MCP] Сервер «{name}» не подключён: {why}."), &[], "curator").await?;
        return Ok(json!({ "ok": true, "granted": false }));
    }
    if !catalog(desk, pid).iter().any(|s| s.name == name) {
        bail!("Сервера «{name}» у проекта нет");
    }
    desk.board.update_task(pid, &id, |t| {
        if !t.mcp_granted.contains(&name) {
            t.mcp_granted.push(name.clone());
        }
    })?;
    desk.board.log(pid, &id, "mcp", &format!("MCP «{name}» дан куратором"));
    schedule_restart(desk, pid, &id, &name);
    Ok(json!({ "ok": true, "granted": true, "note": "Агент перезапустится между ходами с тем же разговором и сервером; сообщение ему уйдёт само." }))
}

/// Сессия задачи перезапускается между ходами (`--resume`, тем же путём, что «MCP изменились»),
/// агенту — сообщение. Нет живой сессии — сервер возьмёт следующий запуск.
fn schedule_restart(desk: &Arc<Desk>, pid: &str, id: &str, name: &str) {
    use crate::claude_api::SessionStatus;
    let (desk, pid, id) = (desk.clone(), pid.to_string(), id.to_string());
    let text = format!("[MCP] Куратор дал сервер «{name}»: сессия перезапущена с тем же разговором, его инструменты (mcp__{name}__…) на месте.");
    tokio::spawn(async move {
        let step = if cfg!(test) { std::time::Duration::from_millis(20) } else { std::time::Duration::from_secs(2) };
        for _ in 0..1800 {
            let Ok(t) = desk.board.task(&pid, &id) else { return };
            match super::session::alive(&desk, t.session_id.as_deref()) {
                None => return,
                Some(s) if s.status == SessionStatus::Idle => {
                    match crate::project_mcp::ops::restart_session(&desk, &s.id).await {
                        Ok(_) => {
                            let _ = super::engine::send_to_task(&desk, &pid, &id, &text, &[], "curator").await;
                        }
                        Err(e) => tracing::warn!("доска {pid}: задача {id} не перезапущена для MCP: {e:#}"),
                    }
                    return;
                }
                Some(_) => tokio::time::sleep(step).await,
            }
        }
    });
}

// ---------- API настроек ----------

/// `GET /api/p/:pid/mcp-tasks` — режим, серверы с ценой.
async fn route_view(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>) -> Response {
    let d = desk.clone();
    match tokio::task::spawn_blocking(move || view(&d, &pid)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

/// `POST /api/p/:pid/mcp-tasks/measure` — проверить серверы прода и проекта (`tools/list`) и записать цену.
async fn route_measure(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>) -> Response {
    let d = desk.clone();
    let p = pid.clone();
    let files: HashSet<String> = tokio::task::spawn_blocking(move || catalog(&d, &p).into_iter().filter(|s| s.group != Group::Web).map(|s| s.file).collect()).await.unwrap_or_default();
    for f in files {
        let results = crate::prod_mcp::probe::probe_file(Path::new(&f), std::time::Duration::from_secs(25)).await;
        record(&desk.paths.data_dir, &pid, &results);
    }
    route_view(State(desk), UrlPath(pid)).await
}

pub fn routes() -> Router<crate::app::AppState> {
    Router::new().route("/api/p/{pid}/mcp-tasks", get(route_view)).route("/api/p/{pid}/mcp-tasks/measure", post(route_measure))
}

#[cfg(test)]
#[path = "mcp_pick_tests.rs"]
mod tests;
