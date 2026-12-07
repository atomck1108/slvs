//! «Граф кода» в панели: настройка проекта, инструменты MCP доски `slvs`, статус индекса и пересборка.
//!
//! Настройка — запись проекта `codeGraph` (действует на лету): `{ "enabled": bool, "models": "all" |
//! "nonClaude" }`. Нет ключа — выключено (существующие проекты не меняются). `nonClaude` — инструменты
//! только у агентов на моделях не из подписки Claude (CLIProxy, BotHub, Cursor): они чаще ищут код
//! grep'ом и читают файлы целиком, а кэша промпта у части провайдеров нет — там экономия заметнее.
//!
//! Инструменты (`find_symbol`, `symbol_context`, `file_outline`) живут в MCP доски `slvs`, поэтому
//! работают у любой модели, которую запускает Claude Code CLI (в том числе через CLIProxy), и не
//! требуют отдельного сервера. Агент задачи ищет в своём worktree (плюс другие репозитории проекта),
//! куратор — в репозиториях проекта. Индекс обновляется перед каждым запросом (только изменённые
//! файлы) и после слияния задачи в базовую ветку (`on_merge`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::Desk;

use super::code_graph::{self, Root};
use super::{Caller, Role};

pub const LIVE_KEY: &str = "codeGraph";
pub const TOOLS: [&str; 3] = ["find_symbol", "symbol_context", "file_outline"];
/// Строка в промпт агента задачи.
pub const PROMPT_HINT: &str = "\nCode search: first find_symbol / symbol_context / file_outline (mcp__slvs__, code graph); whole files only if needed.";
const DEFAULT_BUDGET: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Settings {
    pub enabled: bool,
    /// Только агентам на моделях не Claude.
    pub non_claude_only: bool,
}

impl Settings {
    pub fn from_entry(e: &Value) -> Settings {
        let v = &e[LIVE_KEY];
        Settings { enabled: v["enabled"].as_bool().unwrap_or(false), non_claude_only: v["models"].as_str() == Some("nonClaude") }
    }
}

pub fn settings(desk: &Desk, pid: &str) -> Settings {
    crate::project_store::stored_project(&desk.paths.data_dir, pid).map(|p| Settings::from_entry(&p)).unwrap_or_default()
}

/// Модель, с которой запускается сессия задачи: `tools/list` CLI может прийти раньше, чем она
/// запишется в задачу (`launched_model`).
fn starting() -> &'static std::sync::Mutex<std::collections::HashMap<(String, String), String>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(String, String), String>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default)
}

/// Запуск сессии задачи на `model`: запомнить модель; `true` — у неё будут инструменты графа (подсказка в промпт).
pub fn start_task(desk: &Desk, pid: &str, id: &str, model: Option<&str>) -> bool {
    starting().lock().unwrap_or_else(|e| e.into_inner()).insert((pid.to_string(), id.to_string()), model.unwrap_or_default().to_string());
    enabled_for(desk, &Caller { project: pid.to_string(), role: Role::Task(id.to_string()), chat: None })
}

/// Модель сессии задачи: с которой запускается, запасная, с которой запущена, или заданная.
fn task_model(desk: &Desk, pid: &str, id: &str) -> Option<String> {
    if let Some(m) = starting().lock().unwrap_or_else(|e| e.into_inner()).get(&(pid.to_string(), id.to_string())) {
        return Some(m.clone()).filter(|m| !m.is_empty());
    }
    let t = desk.board.task(pid, id).ok()?;
    t.failover_model.or(t.launched_model).filter(|m| !m.trim().is_empty() && m != "auto")
}

/// Есть ли у этой сессии инструменты графа.
pub fn enabled_for(desk: &Desk, caller: &Caller) -> bool {
    let s = settings(desk, &caller.project);
    if !s.enabled {
        return false;
    }
    match &caller.role {
        Role::Chat => false,
        Role::Curator => !s.non_claude_only || !desk_claude::model_env::is_claude_subscription(desk.board.get(&caller.project).curator.model.as_deref()),
        Role::Task(id) => !s.non_claude_only || !desk_claude::model_env::is_claude_subscription(task_model(desk, &caller.project, id).as_deref()),
    }
}

pub fn is_tool(name: &str) -> bool {
    TOOLS.contains(&name)
}

pub fn tools() -> Vec<Value> {
    let repo = json!({ "type": "string", "description": "repository (for multi-repo projects); empty — all" });
    vec![
        json!({ "name": "find_symbol", "description": "Where a code symbol (function, method, type, class) is defined: file:lines and signature. Instead of grepping for the definition. query — name, part of a name, or Type::method / module::function.",
            "inputSchema": { "type": "object", "properties": { "query": { "type": "string" }, "kind": { "type": "string", "description": "fn, method, struct, enum, trait, class, interface, type, func…" }, "repo": repo, "limit": { "type": "integer" } }, "required": ["query"] } }),
        json!({ "name": "symbol_context", "description": "A whole symbol within a token budget: definition body, its callers (one line per function) and what from the project it uses. Instead of reading whole files.",
            "inputSchema": { "type": "object", "properties": { "name": { "type": "string", "description": "name or Type::method / module::function" }, "budget": { "type": "integer", "description": "tokens, default 2000" }, "repo": repo }, "required": ["name"] } }),
        json!({ "name": "file_outline", "description": "File outline: symbols with lines and signatures — to read only the needed part (Read with offset/limit).",
            "inputSchema": { "type": "object", "properties": { "path": { "type": "string", "description": "path from the repository root or absolute" }, "repo": repo }, "required": ["path"] } }),
    ]
}

/// Токены описаний инструментов графа (как у других серверов в «MCP задачам»).
pub fn tool_tokens() -> u32 {
    super::mcp_pick::estimate_tools(&tools())
}

/// Добавка к цене сервера `slvs` у проекта с включённым графом.
pub fn extra_tokens(desk: &Desk, pid: &str) -> u32 {
    if settings(desk, pid).enabled {
        tool_tokens()
    } else {
        0
    }
}

/// Корни поиска: (имя, папка). Агент задачи — свой worktree вместо базового дерева своего репозитория.
fn roots_for(desk: &Desk, caller: &Caller) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let ctx = super::engine::ctx(desk, &caller.project)?;
    let mut roots: Vec<(String, PathBuf)> = ctx.repos.iter().map(|(n, p)| (n.clone(), PathBuf::from(p))).collect();
    if let Role::Task(id) = &caller.role {
        let t = desk.board.task(&caller.project, id)?;
        if let Some(wt) = t.worktree.as_deref().filter(|w| Path::new(w).is_dir()) {
            let mine = t.repo_name.clone().or_else(|| ctx.default_repo().map(|(n, _)| n.clone())).unwrap_or_default();
            match roots.iter_mut().find(|(n, p)| *n == mine || t.repo.as_deref() == Some(&p.to_string_lossy())) {
                Some(r) => r.1 = PathBuf::from(wt),
                None => roots.insert(0, (mine, PathBuf::from(wt))),
            }
        }
    }
    Ok(roots)
}

fn arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Вызов инструмента графа из сессии `caller`.
pub async fn call(desk: &Arc<Desk>, caller: &Caller, name: &str, a: &Value) -> anyhow::Result<Value> {
    if !enabled_for(desk, caller) {
        anyhow::bail!("Граф кода у проекта {} выключен (Настройки проекта → «Граф кода»)", caller.project);
    }
    let mut roots = roots_for(desk, caller)?;
    if let Some(r) = arg(a, "repo") {
        roots.retain(|(n, p)| n == r || p.to_string_lossy() == r);
        if roots.is_empty() {
            anyhow::bail!("Нет репозитория «{r}» у проекта");
        }
    }
    let (name, a) = (name.to_string(), a.clone());
    let text = tokio::task::spawn_blocking(move || -> anyhow::Result<String> {
        let mut idx = vec![];
        for (n, p) in &roots {
            match code_graph::index(p, false) {
                Ok(i) => idx.push(Root { name: n.clone(), index: i }),
                Err(e) => tracing::warn!("граф кода: {}: {e:#}", p.display()),
            }
        }
        if idx.is_empty() {
            anyhow::bail!("Нет индексируемых репозиториев");
        }
        Ok(match name.as_str() {
            "find_symbol" => code_graph::find_symbol(&idx, arg(&a, "query").unwrap_or(""), arg(&a, "kind"), a["limit"].as_u64().map(|n| n.clamp(1, 100) as usize).unwrap_or(20)),
            "symbol_context" => code_graph::symbol_context(&idx, arg(&a, "name").or(arg(&a, "query")).unwrap_or(""), a["budget"].as_u64().map(|n| n as usize).unwrap_or(DEFAULT_BUDGET)),
            _ => code_graph::file_outline(&idx, arg(&a, "path").unwrap_or("")),
        })
    })
    .await??;
    Ok(Value::String(text))
}

// ---------- статус и пересборка ----------

fn status_file(desk: &Desk, pid: &str) -> PathBuf {
    desk.paths.data_dir.join("code-graph").join(format!("{}.json", pid.replace(['/', '\\'], "_")))
}

/// Пересобрать (или обновить) индексы базовых репозиториев проекта и записать статус.
pub fn rebuild(desk: &Desk, pid: &str, force: bool) -> Value {
    let repos = super::engine::ctx(desk, pid).map(|c| c.repos).unwrap_or_default();
    let mut out = serde_json::Map::new();
    for (name, path) in repos {
        let v = match code_graph::index(Path::new(&path), force) {
            Ok(i) => serde_json::to_value(i.lock().unwrap_or_else(|e| e.into_inner()).stats.clone()).unwrap_or(Value::Null),
            Err(e) => json!({ "error": format!("{e:#}") }),
        };
        out.insert(name, v);
    }
    let v = Value::Object(out);
    let file = status_file(desk, pid);
    if let Err(e) = crate::project_store::write_atomic_private(&file, serde_json::to_string_pretty(&v).unwrap_or_default()) {
        tracing::warn!("граф кода: статус не записать: {e}");
    }
    v
}

/// После слияния задачи — обновить индекс базы (в фоне, только у включённых проектов).
pub fn on_merge(desk: &Arc<Desk>, pid: &str) {
    if !settings(desk, pid).enabled {
        return;
    }
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::task::spawn_blocking(move || rebuild(&d, &p, false));
}

/// Цена описаний инструментов за запрос по таблице цен (без кэша и из кэша), $.
fn overhead(desk: &Desk, tokens: u32) -> Vec<Value> {
    let cs = super::prices::CostSettings::load(&desk.paths.data_dir);
    let mut rows: Vec<Value> = cs
        .prices
        .iter()
        .filter(|p| !p.model.contains('*'))
        .map(|p| {
            json!({ "model": p.model, "uncached": tokens as f64 * p.input / 1e6, "cached": tokens as f64 * p.cache_read / 1e6, "claude": desk_claude::model_env::is_claude_subscription(Some(&p.model)) })
        })
        .collect();
    // Сначала не Claude (вписанные владельцем), дальше по цене без кэша.
    rows.sort_by(|a, b| a["claude"].as_bool().cmp(&b["claude"].as_bool()).then(b["uncached"].as_f64().partial_cmp(&a["uncached"].as_f64()).unwrap_or(std::cmp::Ordering::Equal)));
    rows.truncate(8);
    rows
}

pub fn view(desk: &Desk, pid: &str) -> Value {
    let s = settings(desk, pid);
    let saved: Value = std::fs::read_to_string(status_file(desk, pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
    let repos: Vec<Value> = super::engine::ctx(desk, pid)
        .map(|c| c.repos)
        .unwrap_or_default()
        .into_iter()
        .map(|(name, path)| {
            // Свежее из памяти, иначе — записанное при последней сборке.
            let live = code_graph::cached_stats(Path::new(&path)).filter(|st| !st.built_at.is_empty()).and_then(|st| serde_json::to_value(st).ok());
            let st = live.unwrap_or_else(|| saved[&name].clone());
            json!({ "name": name, "path": path, "stats": st })
        })
        .collect();
    let tokens = tool_tokens();
    json!({
        "enabled": s.enabled,
        "models": if s.non_claude_only { "nonClaude" } else { "all" },
        "engine": "Встроенный индекс символов (эвристики, без LLM, локально)",
        "languages": ["Rust", "TypeScript/JavaScript", "GDScript", "Python", "C/C++", "Go"],
        "tools": TOOLS,
        "toolTokens": tokens,
        "overhead": overhead(desk, tokens),
        "repos": repos,
    })
}

async fn route_view(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>) -> Response {
    let d = desk.clone();
    match tokio::task::spawn_blocking(move || view(&d, &pid)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("{e}")).into_response(),
    }
}

/// `POST /api/p/:pid/code-graph/rebuild` — пересобрать индексы с нуля.
async fn route_rebuild(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>) -> Response {
    let (d, p) = (desk.clone(), pid.clone());
    let _ = tokio::task::spawn_blocking(move || rebuild(&d, &p, true)).await;
    route_view(State(desk), UrlPath(pid)).await
}

pub fn routes() -> Router<crate::app::AppState> {
    Router::new().route("/api/p/{pid}/code-graph", get(route_view)).route("/api/p/{pid}/code-graph/rebuild", post(route_rebuild))
}
