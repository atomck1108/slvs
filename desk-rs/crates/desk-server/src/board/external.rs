//! Доска для внешних агентов: Claude Code или Codex из обычного терминала подключаются к MCP
//! доски (`POST /mcp/external`) по своему токену из карточки «Внешние агенты» в настройках.
//!
//! Токены — в `DATA_DIR/external_agents.json` (права 0600) только хэшем sha256: сам токен
//! показывается один раз при создании и в журнал не попадает (`mask_token`). Права два уровня:
//! `read` (проекты, задачи, вывод, ожидание) и `manage` (ещё завести, запустить, написать агенту,
//! остановить). Проект передаётся явно (`project`). Инструменты сессий панели (report, ask_curator,
//! план, разрешения агентов) внешнему клиенту не отдаются. По умолчанию — только с localhost;
//! из LAN и Tailscale (удалённый вход панели) — галочкой `allowRemote`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::app::{ApiError, AppState, Remote};
use crate::devices::ct_eq;
use crate::util::{read_json, write_json_private};
use crate::Desk;

use super::mcp::{need, rpc_error, rpc_result, str_arg};
use super::{actions, engine, session, store};

pub const FILE: &str = "external_agents.json";
/// Начало каждого токена: по нему токен видно в тексте и его можно замаскировать.
pub const PREFIX: &str = "slvs_ext_";
/// Путь MCP для внешних клиентов.
pub const MCP_PATH: &str = "/mcp/external";
/// Дольше одного вызова `wait_task` не ждём: у HTTP-клиента MCP в Claude Code запрос
/// обрывается около 60 с («The operation timed out»), ответ должен успеть раньше.
/// Дольше — повторным вызовом с прежними status / phase_status.
const MAX_WAIT: u64 = 50;
const _: () = assert!(MAX_WAIT < 60, "wait_task должен ответить раньше таймаута клиента");
/// `lastUsedAt` пишется на диск не чаще раза в минуту.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// Права токена.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Только чтение: проекты, задачи, вывод агента, ожидание смены фазы.
    Read,
    /// Управление: ещё завести, запустить, написать агенту, остановить.
    Manage,
}

impl Scope {
    pub fn parse(s: &str) -> Option<Scope> {
        match s.trim() {
            "read" => Some(Scope::Read),
            "manage" => Some(Scope::Manage),
            _ => None,
        }
    }
}

/// Токен на диске: хэш вместо самого токена.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    name: String,
    scope: Scope,
    /// sha256 токена, hex.
    hash: String,
    /// Маска для списка: `slvs_ext_ab12…`.
    hint: String,
    created_at: String,
    #[serde(default)]
    last_used_at: Option<String>,
    /// Проекты, к которым токен допущен (id); пусто — все.
    #[serde(default)]
    projects: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FileData {
    /// Пускать с удалённого входа (LAN, Tailscale). По умолчанию — только localhost.
    allow_remote: bool,
    tokens: Vec<Stored>,
}

/// Токен в списке карточки (без хэша).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenView {
    pub id: String,
    pub name: String,
    pub scope: Scope,
    pub hint: String,
    pub created_at: String,
    pub last_used_at: Option<String>,
    /// Допущенные проекты; пусто — все.
    pub projects: Vec<String>,
}

impl From<&Stored> for TokenView {
    fn from(s: &Stored) -> TokenView {
        TokenView {
            id: s.id.clone(),
            name: s.name.clone(),
            scope: s.scope,
            hint: s.hint.clone(),
            created_at: s.created_at.clone(),
            last_used_at: s.last_used_at.clone(),
            projects: s.projects.clone(),
        }
    }
}

/// Кто вызывает MCP: токен, его имя и права.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub scope: Scope,
    /// Допущенные проекты; пусто — все.
    pub projects: Vec<String>,
}

impl Agent {
    /// Допущен ли токен к проекту.
    pub fn may(&self, pid: &str) -> bool {
        self.projects.is_empty() || self.projects.iter().any(|p| p == pid)
    }
}

/// Токены внешних агентов.
pub struct External {
    file: PathBuf,
    data: Mutex<FileData>,
    saved_at: Mutex<Option<Instant>>,
}

/// sha256 токена, hex.
pub fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.trim().as_bytes()))
}

/// Маска токена для журнала и списка: `slvs_ext_ab12…`; чужая строка — `•••`.
pub fn mask_token(token: &str) -> String {
    let t = token.trim();
    match t.strip_prefix(PREFIX) {
        Some(rest) if rest.len() > 8 => format!("{PREFIX}{}…", &rest[..4]),
        _ if t.is_empty() => String::new(),
        _ => "•••".into(),
    }
}

/// Все токены в тексте (`slvs_ext_…`) — маской: для строк журнала и ошибок.
pub fn mask_in(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(PREFIX) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail[PREFIX.len()..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).map(|n| n + PREFIX.len()).unwrap_or(tail.len());
        out.push_str(&mask_token(&tail[..end]));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn random_b64(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

impl External {
    pub fn load(data_dir: &Path) -> External {
        let file = data_dir.join(FILE);
        let data = read_json(&file).unwrap_or_default();
        External { file, data: Mutex::new(data), saved_at: Mutex::new(None) }
    }

    fn save(&self, data: &FileData) {
        if let Err(e) = write_json_private(&self.file, data) {
            tracing::warn!("{FILE}: {e}");
        }
        *self.saved_at.lock().unwrap() = Some(Instant::now());
    }

    pub fn list(&self) -> Vec<TokenView> {
        self.data.lock().unwrap().tokens.iter().map(TokenView::from).collect()
    }

    pub fn allow_remote(&self) -> bool {
        self.data.lock().unwrap().allow_remote
    }

    pub fn set_allow_remote(&self, on: bool) {
        let mut d = self.data.lock().unwrap();
        d.allow_remote = on;
        self.save(&d);
    }

    /// Новый токен: сам токен возвращается один раз, на диск — только хэш.
    pub fn create(&self, name: &str, scope: Scope, projects: &[String]) -> anyhow::Result<(String, TokenView)> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 60 {
            bail!("Имя токена — от 1 до 60 символов");
        }
        let mut d = self.data.lock().unwrap();
        if d.tokens.iter().any(|t| t.name.eq_ignore_ascii_case(name)) {
            bail!("Токен с именем «{name}» уже есть");
        }
        let token = format!("{PREFIX}{}", random_b64(32));
        let s = Stored {
            id: random_hex(6),
            name: name.to_string(),
            scope,
            hash: hash(&token),
            hint: mask_token(&token),
            created_at: store::now(),
            last_used_at: None,
            projects: projects.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect(),
        };
        let view = TokenView::from(&s);
        d.tokens.push(s);
        self.save(&d);
        tracing::info!("внешние агенты: создан токен «{name}» ({})", view.hint);
        Ok((token, view))
    }

    /// Отозвать: следующий запрос с этим токеном получит 401.
    pub fn revoke(&self, id: &str) -> bool {
        let mut d = self.data.lock().unwrap();
        let n = d.tokens.len();
        d.tokens.retain(|t| t.id != id);
        let gone = d.tokens.len() != n;
        if gone {
            self.save(&d);
        }
        gone
    }

    /// Чей токен; заодно отметка «последний раз использован».
    pub fn check(&self, token: &str) -> Option<Agent> {
        let token = token.trim();
        if !token.starts_with(PREFIX) {
            return None;
        }
        let h = hash(token);
        let mut d = self.data.lock().unwrap();
        let t = d.tokens.iter_mut().find(|t| ct_eq(t.hash.as_bytes(), h.as_bytes()))?;
        t.last_used_at = Some(store::now());
        let agent = Agent { id: t.id.clone(), name: t.name.clone(), scope: t.scope, projects: t.projects.clone() };
        let due = self.saved_at.lock().unwrap().is_none_or(|at| at.elapsed() >= SAVE_EVERY);
        if due {
            self.save(&d);
        }
        Some(agent)
    }
}

// ---------- инструменты ----------

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": props, "required": required } })
}
fn s(d: &str) -> Value {
    json!({ "type": "string", "description": d })
}

/// Инструменты, которые меняют доску: только токену с правами «управление».
pub const MANAGE_TOOLS: [&str; 4] = ["create_task", "start_task", "send_to_task", "cancel_task"];

/// Инструменты внешнего клиента под права токена.
pub fn tools(scope: Scope) -> Vec<Value> {
    let project = || s("project id from list_projects");
    let id = || s("task id or its number (12 or #12)");
    let mut list = vec![
        tool("list_projects", "S.L.V.S. projects with their own board: id, name, number of tasks.", json!({}), &[]),
        tool("list_tasks", "Board tasks in queue order, one line each: #N id status/phase %, priority, size, title, why it stands, open deps, report.", {
            let mut p = super::mcp_out::list_props();
            p["project"] = project();
            p
        }, &["project"]),
        tool("get_task", "One task: description, branch, worktree, recent history, quality gates.", json!({ "project": project(), "task_id": id(), "verbose": { "type": "boolean", "description": "all fields and full texts" } }), &["project", "task_id"]),
        tool(
            "read_task_output",
            "The agent's last replies (tail, clipped) and phase status.",
            json!({ "project": project(), "task_id": id(), "limit": { "type": "integer", "description": "items, default 6" }, "full": { "type": "boolean", "description": "unclipped texts" } }),
            &["project", "task_id"],
        ),
        tool(
            "wait_task",
            "Wait until the task changes phase or state (until: phase, default) or reaches Done (until: done). Returns changed, from, now and the task. timeout_secs: up to 50 (default 50); on timeout (changed: false) call again to keep waiting. Pass status / phase_status you saw before (from start_task, list_tasks or the previous wait_task `now`), otherwise the state at call time is the baseline and a change that already happened is missed.",
            json!({
                "project": project(), "task_id": id(), "until": s("phase | done"),
                "timeout_secs": { "type": "integer", "description": "how long to wait, s (≤ 50)" },
                "status": s("status you saw before"), "phase_status": s("phase_status you saw before")
            }),
            &["project", "task_id"],
        ),
    ];
    if scope == Scope::Manage {
        list.extend([
            tool(
                "create_task",
                "Create a task on the board in Backlog (marked with your token name; the curator is notified). start: planning|running — start at once.",
                json!({
                    "project": project(), "title": s("briefly, what to do"), "description": s("what to do, data"),
                    "acceptance": s("acceptance criteria: «готово, когда…» — verifiable, item by item"),
                    "model": s("agent model or empty — board default"), "repo": s("repository (multi-repo projects)"),
                    "priority": s("urgent | high | normal (default) | low"), "start": s("planning | running"),
                    "size": s("S | M | L if clear")
                }),
                &["project", "title"],
            ),
            tool("start_task", "Start a task from Backlog: phase planning (default) or running.", json!({ "project": project(), "task_id": id(), "phase": s("planning | running"), "model": s("model for this run") }), &["project", "task_id"]),
            tool("send_to_task", "Message to the task agent (arrives between its turns).", json!({ "project": project(), "task_id": id(), "message": s("text") }), &["project", "task_id", "message"]),
            tool("cancel_task", "Stop the task agent (the turn is interrupted, the session closes).", json!({ "project": project(), "task_id": id() }), &["project", "task_id"]),
        ]);
    }
    list
}

/// Проект из аргумента: id или имя, только со своей доской и из допущенных токену.
fn project(desk: &Desk, agent: &Agent, a: &Value) -> anyhow::Result<String> {
    let p = need(a, "project")?;
    let found = desk.config().all_projects().find(|w| w.id == p || w.name.eq_ignore_ascii_case(p)).map(|w| w.id.clone());
    match found {
        Some(id) if !agent.may(&id) => bail!("Нет доступа к проекту {id}: токен «{}» к нему не допущен", agent.name),
        Some(id) if super::native(&desk.config(), &id) => Ok(id),
        Some(id) => bail!("У проекта {id} нет своей доски S.L.V.S."),
        None => bail!("Нет проекта «{p}»: см. list_projects"),
    }
}

/// Источник задачи внешнего агента на доске.
pub fn source_of(name: &str) -> String {
    format!("external:{name}")
}

/// Состояние задачи, по которому `wait_task` видит смену фазы.
fn state(t: &store::Task) -> Value {
    json!({ "status": t.status, "phase_status": t.phase_status, "pending_phase": t.pending_phase })
}

async fn wait_task(desk: &Arc<Desk>, pid: &str, id: &str, a: &Value) -> anyhow::Result<Value> {
    let until_done = match str_arg(a, "until").unwrap_or("phase") {
        "phase" => false,
        "done" => true,
        u => bail!("until: phase или done, не {u}"),
    };
    let secs = a.get("timeout_secs").and_then(Value::as_u64).unwrap_or(MAX_WAIT).clamp(1, MAX_WAIT);
    // Подписка до первого взгляда на задачу: смена между ними не теряется.
    let mut rx = desk.bus.subscribe();
    let t0 = desk.board.task(pid, id)?;
    let mut from = state(&t0);
    if let Some(s) = str_arg(a, "status") {
        from["status"] = json!(s);
    }
    if let Some(s) = str_arg(a, "phase_status") {
        from["phase_status"] = json!(s);
    }
    let started = Instant::now();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let Ok(t) = desk.board.task(pid, id) else {
            return Ok(json!({ "changed": true, "deleted": true, "from": from, "waited_secs": started.elapsed().as_secs() }));
        };
        let now = state(&t);
        let hit = if until_done { t.status == "done" } else { now != from };
        if hit {
            let b = desk.board.get(pid);
            return Ok(json!({ "changed": true, "from": from, "now": now, "waited_secs": started.elapsed().as_secs(), "task": super::mcp::task_summary(&b, &t) }));
        }
        // Событие доски этого проекта — сразу проверить; без событий — раз в 2 с.
        let tick = tokio::time::sleep(Duration::from_secs(2));
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                return Ok(json!({ "changed": false, "timeout": true, "from": from, "now": now, "waited_secs": started.elapsed().as_secs() }));
            }
            _ = rx.recv() => {}
            _ = tick => {}
        }
    }
}

/// Вызов инструмента внешним агентом.
pub async fn call(desk: &Arc<Desk>, agent: &Agent, name: &str, a: &Value) -> anyhow::Result<Value> {
    if !tools(Scope::Manage).iter().any(|t| t["name"] == name) {
        bail!("Инструмент {name} недоступен внешнему агенту");
    }
    if agent.scope == Scope::Read && MANAGE_TOOLS.contains(&name) {
        bail!("Нет прав: токен «{}» только для чтения, {name} доступен токену с правами «управление»", agent.name);
    }
    if name == "list_projects" {
        let list: Vec<Value> = desk
            .config()
            .all_projects()
            .filter(|p| super::native(&desk.config(), &p.id) && agent.may(&p.id))
            .map(|p| json!({ "id": p.id, "name": p.name, "tasks": desk.board.get(&p.id).tasks.len() }))
            .collect();
        return Ok(json!({ "projects": list }));
    }
    let pid = project(desk, agent, a)?;
    let pid = pid.as_str();
    let resolved = super::mcp::resolve_refs(&desk.board.get(pid), a);
    let a = &resolved;
    let who = format!("внешний агент «{}»", agent.name);
    match name {
        "list_tasks" => super::mcp::list_tasks(desk, pid, a),
        "get_task" => super::mcp::get_task(desk, pid, need(a, "task_id")?, super::mcp::flag(a, "verbose")),
        "read_task_output" => engine::read_output(desk, pid, need(a, "task_id")?, super::mcp::limit(a), super::mcp::flag(a, "full")).await,
        "wait_task" => wait_task(desk, pid, need(a, "task_id")?, a).await,
        "create_task" => {
            let mut n = super::mcp::new_task(a, &source_of(&agent.name))?;
            // Только поля из схемы: без файлов, зависимостей, собеседников и Redmine.
            n.files.clear();
            n.deps.clear();
            n.peers.clear();
            n.mcp.clear();
            n.redmine = None;
            let t = engine::create_task(desk, pid, n).await?;
            let phase = str_arg(a, "start");
            let started = match phase {
                Some(p) => Some(actions::start(desk, pid, &t.id, p, None, actions::Who::External).await?),
                None => None,
            };
            let what = match phase {
                Some(p) => format!("заведена внешним агентом «{}» и запущена ({p})", agent.name),
                None => format!("заведена внешним агентом «{}» (в Backlog)", agent.name),
            };
            session::curator_note(desk, pid, &t.id, &what, false).await;
            Ok(json!({ "id": t.id, "number": t.number, "status": "backlog", "repo": t.repo_name, "started": started }))
        }
        "start_task" => {
            let id = need(a, "task_id")?;
            let phase = str_arg(a, "phase").unwrap_or("planning");
            let mut r = actions::start(desk, pid, id, phase, str_arg(a, "model"), actions::Who::External).await?;
            // Состояние сразу после запуска — база для wait_task (status / phase_status).
            if let (Ok(t), Some(o)) = (desk.board.task(pid, id), r.as_object_mut()) {
                o.insert("phase_status".into(), json!(t.phase_status));
            }
            session::curator_note(desk, pid, id, &format!("{who} запустил задачу ({phase})"), false).await;
            Ok(r)
        }
        "send_to_task" => {
            let id = need(a, "task_id")?;
            let text = str_arg(a, "message").or_else(|| str_arg(a, "text")).ok_or_else(|| anyhow!("Нужен параметр message"))?;
            engine::send_to_task(desk, pid, id, text, &[], &who).await
        }
        "cancel_task" => {
            let id = need(a, "task_id")?;
            let r = actions::cancel(desk, pid, id).await?;
            session::curator_note(desk, pid, id, &format!("{who} остановил агента задачи"), false).await;
            Ok(r)
        }
        _ => bail!("Инструмент {name} недоступен внешнему агенту"),
    }
}

/// Один запрос JSON-RPC внешнего клиента; `None` — уведомление.
pub async fn handle(desk: &Arc<Desk>, agent: &Agent, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let version = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(super::mcp::PROTOCOL);
            rpc_result(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "slvs", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "S.L.V.S. project board. Call list_projects first, then pass project to every other tool.",
                }),
            )
        }
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => rpc_result(&id, json!({ "tools": tools(agent.scope) })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            tracing::info!("внешний агент «{}»: {name}", agent.name);
            let (text, is_error) = match call(desk, agent, name, &args).await {
                Ok(v) => {
                    let text = if let Value::String(s) = v { s } else { serde_json::to_string(&v).unwrap_or_default() };
                    // Слишком длинный ответ — в файл проекта (если проект известен и доступен токену).
                    let spill_to = project(desk, agent, &args).ok().filter(|_| text.len() > super::mcp_out::SPILL_AT);
                    (match spill_to {
                        Some(pid) => super::mcp_out::spill(desk, &pid, name, text),
                        None => text,
                    }, false)
                }
                Err(e) => (mask_in(&format!("{e:#}")), true),
            };
            rpc_result(&id, json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
        }
        _ => rpc_error(&id, -32601, &format!("Method not found: {method}")),
    })
}

/// Строка журнала об отказе: токен — только маской.
pub fn rejected_line(token: &str) -> String {
    format!("внешний MCP: токен не принят ({})", if token.trim().is_empty() { "нет".to_string() } else { mask_token(token) })
}

fn deny(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

/// `POST /mcp/external`.
pub async fn route(State(desk): State<AppState>, remote: Option<Extension<Remote>>, headers: HeaderMap, body: Bytes) -> Response {
    let remote = remote.is_some_and(|Extension(r)| r.0);
    if remote && !desk.external.allow_remote() {
        return deny(StatusCode::FORBIDDEN, "Внешние агенты — только с localhost: доступ из LAN и Tailscale включается в настройках («Внешние агенты»)");
    }
    if !remote && !crate::app::is_local_host(headers.get("host").and_then(|v| v.to_str().ok()).unwrap_or("")) {
        return deny(StatusCode::FORBIDDEN, "Только localhost");
    }
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").trim();
    let Some(agent) = desk.external.check(token) else {
        tracing::warn!("{}", rejected_line(token));
        return deny(StatusCode::UNAUTHORIZED, "Неизвестный или отозванный токен внешнего агента");
    };
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(rpc_error(&Value::Null, -32700, "Parse error"))).into_response();
    };
    match msg {
        Value::Array(list) => {
            let mut out = Vec::new();
            for m in &list {
                if let Some(r) = handle(&desk, &agent, m).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { Json(Value::Array(out)).into_response() }
        }
        m => match handle(&desk, &agent, &m).await {
            Some(r) => Json(r).into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

// ---------- карточка настроек ----------

fn status_json(desk: &Desk) -> Value {
    let r = &desk.config().remote;
    let remote_urls: Vec<String> = if r.enabled { crate::app::lan_urls(r.port).into_iter().map(|u| format!("{}{MCP_PATH}", u.trim_end_matches('/'))).collect() } else { vec![] };
    json!({
        "tokens": desk.external.list(),
        "allowRemote": desk.external.allow_remote(),
        "url": format!("{}{MCP_PATH}", desk.board.base_url(&desk.config())),
        "remoteEnabled": r.enabled,
        "remoteUrls": remote_urls,
        "projects": desk.config().all_projects().filter(|p| super::native(&desk.config(), &p.id)).map(|p| json!({ "id": p.id, "name": p.name })).collect::<Vec<_>>(),
    })
}

async fn route_status(State(desk): State<AppState>) -> Result<Response, ApiError> {
    Ok(Json(status_json(&desk)).into_response())
}

#[derive(Deserialize)]
struct CreateBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    scope: String,
    /// Допущенные проекты; пусто — все.
    #[serde(default)]
    projects: Vec<String>,
}

async fn route_create(State(desk): State<AppState>, body: Bytes) -> Result<Response, ApiError> {
    let b: CreateBody = serde_json::from_slice(&body).map_err(|_| ApiError::new(400, "Нужно {name, scope}"))?;
    let scope = Scope::parse(&b.scope).ok_or_else(|| ApiError::new(400, "scope: read или manage"))?;
    if let Some(p) = b.projects.iter().find(|p| desk.config().project(p).is_none()) {
        return Err(ApiError::new(400, format!("Нет проекта {p}")));
    }
    let (token, item) = desk.external.create(&b.name, scope, &b.projects).map_err(|e| ApiError::new(400, format!("{e:#}")))?;
    let mut v = status_json(&desk);
    v["created"] = json!({ "token": token, "item": item });
    Ok(Json(v).into_response())
}

async fn route_revoke(State(desk): State<AppState>, UrlPath(id): UrlPath<String>) -> Result<Response, ApiError> {
    if !desk.external.revoke(&id) {
        return Err(ApiError::new(404, "Нет такого токена"));
    }
    Ok(Json(status_json(&desk)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsBody {
    allow_remote: bool,
}

async fn route_settings(State(desk): State<AppState>, body: Bytes) -> Result<Response, ApiError> {
    let b: SettingsBody = serde_json::from_slice(&body).map_err(|_| ApiError::new(400, "Нужно {allowRemote}"))?;
    desk.external.set_allow_remote(b.allow_remote);
    Ok(Json(status_json(&desk)).into_response())
}

/// `GET /mcp/external`: поток сервера не поддерживается.
async fn route_get() -> Response {
    StatusCode::METHOD_NOT_ALLOWED.into_response()
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(MCP_PATH, post(route).get(route_get))
        .route("/api/external-agents", get(route_status))
        .route("/api/external-agents/tokens", post(route_create))
        .route("/api/external-agents/tokens/{id}", delete(route_revoke))
        .route("/api/external-agents/settings", post(route_settings))
}
