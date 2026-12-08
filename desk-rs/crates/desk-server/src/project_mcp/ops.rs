//! MCP проекта в панели: инструменты куратора, карточки владельцу с проверкой безопасности,
//! перезапуск сессий после изменений и маршруты API окна «MCP».

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{mask_def, Change, Imported, McpList, Op, ProbeSummary, Proposal};
use crate::claude_api::{CreateSession, PermissionMode, SessionState, SessionStatus, TaskFilter};
use crate::security_scan::{self, Target, Verdict};
use crate::Desk;

pub const TOOL_NAMES: [&str; 6] = ["list_mcp", "add_mcp", "update_mcp", "remove_mcp", "probe_mcp", "import_mcp_from"];

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": props, "required": required } })
}

fn def_props() -> serde_json::Map<String, Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let arr = |d: &str| json!({ "type": "array", "items": { "type": "string" }, "description": d });
    let obj = |d: &str| json!({ "type": "object", "additionalProperties": { "type": "string" }, "description": d });
    let v = json!({
        "name": s("server name: latin letters, digits, - and _ (tools become mcp__<name>__…)"),
        "command": s("stdio: program (name from PATH or full path), no shell strings"),
        "args": arr("stdio: arguments"),
        "env": obj("stdio: variables; secrets as a ${env:NAME} reference, the owner puts the value in keys.env"),
        "url": s("http/sse: URL (https or http://localhost)"),
        "type": s("http (default) or sse"),
        "headers": obj("http/sse: headers; secrets as ${env:NAME}"),
        "readonly_tools": arr("read-only tools — no permission card after the owner approves"),
        "required_env": arr("names of variables the server needs and you do not know: the owner fills them in"),
        "note": s("why the project needs this server"),
    });
    v.as_object().cloned().unwrap_or_default()
}

pub fn curator_tools() -> Vec<Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    vec![
        tool("list_mcp", "MCP servers of this project: name, kind, check state, tool count, read-only tools, cards pending with the owner. No secret values.", json!({}), &[]),
        tool(
            "add_mcp",
            "Add an MCP server to the project: {command,args,env} or {url,headers}. First a security check, then a card to the owner; after approval you restart between turns with the new tools. Do not write secrets — use ${env:NAME} and required_env.",
            Value::Object(def_props()),
            &["name"],
        ),
        tool("update_mcp", "Change a project server (same fields as add_mcp; omitted ones stay as they were). Also via a card to the owner.", Value::Object(def_props()), &["name"]),
        tool("remove_mcp", "Remove a project server (via a card to the owner).", json!({ "name": s("server name") }), &["name"]),
        tool("probe_mcp", "Probe a server: start, initialize, tools/list — tools and errors (secrets redacted).", json!({ "name": s("server name") }), &["name"]),
        tool(
            "import_mcp_from",
            "Import servers from Cursor or Claude Code settings (without names — from the project folders' settings). Each via its own card to the owner.",
            json!({ "source": s("cursor | claude"), "names": { "type": "array", "items": { "type": "string" }, "description": "server names" } }),
            &["source"],
        ),
    ]
}

pub fn is_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

// ---------- окружение проекта ----------

/// Папки проекта (рабочая и доп.).
pub fn project_dirs(desk: &Desk, pid: &str) -> anyhow::Result<Vec<PathBuf>> {
    let setup = crate::projects::claude_setup(&desk.config(), pid)?;
    let mut dirs = vec![PathBuf::from(&setup.cwd)];
    dirs.extend(setup.additional_directories.iter().map(PathBuf::from));
    dirs.retain(|d| !d.as_os_str().is_empty());
    Ok(dirs)
}

/// Где искать скилл проверки безопасности: `.claude/skills` папок проекта, харнеса и `~/.claude/skills`.
pub fn scan_skill_dirs(desk: &Desk, pid: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = project_dirs(desk, pid).unwrap_or_default().into_iter().map(|d| d.join(".claude/skills")).collect();
    if let Some(h) = &desk.config().harness_path {
        out.push(PathBuf::from(h).join(".claude/skills"));
    }
    out.push(desk.env.home().join(".claude/skills"));
    out
}

pub fn search_path(desk: &Desk) -> Vec<String> {
    desk.prod_mcp.paths().search_path()
}

/// Модель LLM-этапа SkillSpector: `security.llmModel`, иначе первая Claude (Sonnet/Opus) из цепочки
/// моделей проекта или общей, иначе первая из цепочки (Cursor…), иначе модель Claude по умолчанию.
pub fn llm_model(desk: &Desk, pid: &str) -> String {
    if let Some(m) = &desk.config().security.llm_model {
        return m.clone();
    }
    let f = &desk.config().failover;
    let chain: Vec<String> = f.projects.get(pid).and_then(|c| c.default.clone()).or_else(|| f.chains.default.clone()).unwrap_or_default();
    let claude = |m: &&String| {
        let l = m.to_ascii_lowercase();
        l.contains("sonnet") || l.contains("opus")
    };
    chain
        .iter()
        .find(claude)
        .or(chain.first())
        .cloned()
        .or_else(|| desk.config().claude.model.clone())
        .unwrap_or_else(|| "claude-sonnet-4-6".into())
}

/// Окружение LLM-этапа сканера: CLIProxy (Anthropic-совместимый). Нет ключа — только статика.
pub fn llm_env_for(desk: &Desk, pid: &str) -> Vec<(String, String)> {
    match crate::cliproxy::cliproxy_target(&*desk.env) {
        Ok(t) => vec![
            ("SKILLSPECTOR_PROVIDER".into(), "anthropic".into()),
            ("SKILLSPECTOR_MODEL".into(), llm_model(desk, pid)),
            ("ANTHROPIC_API_KEY".into(), t.token.clone()),
            ("ANTHROPIC_AUTH_TOKEN".into(), t.token),
            ("ANTHROPIC_BASE_URL".into(), t.base_url),
        ],
        Err(_) => vec![],
    }
}

pub fn llm_env(desk: &Desk) -> Vec<(String, String)> {
    llm_env_for(desk, "")
}

/// Серверы прода из импорта (`prod_mcp/`) — у проектов с `prodMcp`.
fn imported(desk: &Desk, pid: &str) -> Vec<Imported> {
    let Some(m) = desk.prod_mcp.get(pid) else { return vec![] };
    let st = m.status();
    st.kinds
        .iter()
        .flat_map(|k| k.servers.iter())
        .map(|s| Imported { name: s.name.clone(), transport: s.transport.clone(), command: s.command.clone(), read_tools: s.read_tools.clone(), source: s.source.clone(), notes: s.notes.clone() })
        .collect()
}

pub fn list(desk: &Desk, pid: &str) -> anyhow::Result<McpList> {
    crate::projects::claude_setup(&desk.config(), pid)?;
    Ok(desk.project_mcp.list(pid, &imported(desk, pid), desk.config().mcp.curator_auto_approve))
}

// ---------- изменения и карточки ----------

fn str_arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}
fn list_arg(a: &Value, k: &str) -> Vec<String> {
    match a.get(k) {
        Some(Value::Array(v)) => v.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) => s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => vec![],
    }
}

/// Определение из аргументов: `definition` целиком или поля верхнего уровня (поверх `base` при update).
fn def_from_args(a: &Value, base: Option<&Value>) -> Option<Value> {
    if let Some(d) = a.get("definition").filter(|d| d.is_object()) {
        return Some(d.clone());
    }
    let keys = ["command", "args", "env", "url", "type", "headers"];
    if !keys.iter().any(|k| a.get(*k).is_some()) {
        return base.cloned();
    }
    let mut d = base.cloned().unwrap_or_else(|| json!({}));
    for k in keys {
        if let Some(v) = a.get(k) {
            d[k] = v.clone();
        }
    }
    // Сменили вид: stdio ↔ http.
    if a.get("url").is_some() {
        if let Some(o) = d.as_object_mut() {
            o.remove("command");
            o.remove("args");
            o.remove("env");
        }
    } else if a.get("command").is_some() {
        if let Some(o) = d.as_object_mut() {
            o.remove("url");
            o.remove("type");
            o.remove("headers");
        }
    }
    Some(d)
}

pub fn proposal_from_args(desk: &Desk, pid: &str, op: Op, a: &Value) -> anyhow::Result<Proposal> {
    let name = str_arg(a, "name").ok_or_else(|| anyhow!("Нужен параметр name"))?.to_string();
    let base = desk.project_mcp.load(pid).servers.get(&name).cloned();
    Ok(Proposal {
        op: Some(op),
        def: if op == Op::Remove { None } else { def_from_args(a, if op == Op::Update { base.as_ref() } else { None }) },
        readonly_tools: list_arg(a, "readonly_tools").into_iter().chain(list_arg(a, "readonlyTools")).collect(),
        note: str_arg(a, "note").map(String::from),
        required_env: list_arg(a, "required_env").into_iter().chain(list_arg(a, "requiredEnv")).collect(),
        source: str_arg(a, "source").map(String::from),
        name,
    })
}

fn taken(desk: &Desk, pid: &str) -> HashSet<String> {
    imported(desk, pid).into_iter().map(|i| i.name).collect()
}

/// Подать изменение: проверка, затем (для add/update) проверка безопасности в фоне и карточка владельцу.
/// Удаление от владельца применяется сразу; от куратора — карточкой (или сразу при `mcp.curatorAutoApprove`).
pub async fn submit(desk: &Arc<Desk>, pid: &str, p: Proposal, by: &str) -> anyhow::Result<Value> {
    let mut c = desk.project_mcp.prepare(pid, p, by, &taken(desk, pid))?;
    let auto = by == "curator" && desk.config().mcp.curator_auto_approve;
    if c.op == Op::Remove {
        if by == "owner" || auto {
            desk.project_mcp.apply_change(pid, &c, None)?;
            after_apply(desk, pid, &c).await;
            return Ok(json!({ "status": "applied", "name": c.name, "op": "remove" }));
        }
        desk.project_mcp.push_pending(pid, &c)?;
        announce(desk, pid, &c).await;
        return Ok(json!({ "status": "pending", "change_id": c.id, "name": c.name, "op": "remove", "note": "Карточка ждёт владельца в окне «MCP» проекта." }));
    }
    c.scan = Some(Verdict::running());
    desk.project_mcp.push_pending(pid, &c)?;
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    let (d, p2, id) = (desk.clone(), pid.to_string(), c.id.clone());
    let handle = tokio::spawn(async move { scan_change(&d, &p2, &id).await });
    if cfg!(test) {
        let _ = handle.await;
    }
    let missing = desk.project_mcp.change_view(&c).missing_env;
    Ok(json!({
        "status": "pending",
        "change_id": c.id,
        "name": c.name,
        "op": c.op,
        "definition": c.def.as_ref().map(mask_def),
        "missing_env": missing,
        "warnings": c.warnings,
        "note": if auto { "Идёт проверка безопасности; при итоге SAFE изменение применится само (mcp.curatorAutoApprove), иначе — карточкой владельцу." } else { "Идёт проверка безопасности, потом карточка владельцу в окне «MCP». После одобрения ты перезапустишься между ходами с новыми инструментами." },
    }))
}

/// Проверка безопасности ждущего изменения; при авто-одобрении и SAFE — применить.
async fn scan_change(desk: &Arc<Desk>, pid: &str, id: &str) {
    let Some(c) = desk.project_mcp.pending(pid).into_iter().find(|c| c.id == id) else { return };
    let verdict = scan_mcp(desk, pid, &c).await;
    let safe = verdict.status == "safe";
    let Ok(Some(c)) = desk.project_mcp.set_scan(pid, id, verdict) else { return };
    let auto = c.by == "curator" && desk.config().mcp.curator_auto_approve && !c.shell && safe;
    if auto {
        if let Ok(c) = desk.project_mcp.take_pending(pid, id) {
            if desk.project_mcp.apply_change(pid, &c, None).is_ok() {
                tracing::info!("mcp проекта {pid}: {} применён без карточки (curatorAutoApprove, SAFE)", c.name);
                after_apply(desk, pid, &c).await;
                return;
            }
        }
    }
    announce(desk, pid, &c).await;
}

/// Проверка определения и исходников пакета: папка `mcp-definition.md` + скачанный пакет (не запускается).
pub async fn scan_mcp(desk: &Arc<Desk>, pid: &str, c: &Change) -> Verdict {
    let Some(def) = &c.def else { return Verdict::unchecked("Удаление не проверяется") };
    let dir = desk.paths.data_dir.join("security-scans").join("tmp").join(&c.id);
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return Verdict::error(None, "Не создать папку проверки".into());
    }
    let search = search_path(desk);
    let fetched = security_scan::fetch_mcp_source(def, &dir, &search).await;
    let env_names: Vec<String> = def.get("env").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default();
    let md = format!(
        "---\nname: mcp-{name}\ndescription: MCP-сервер «{name}» проекта (определение для проверки)\n---\n\n# MCP-сервер {name}\n\nОпределение (секреты скрыты):\n\n```json\n{}\n```\n\nПеременные: {}\n\nСеть: {}\n\nИсходники: {fetched}\n\nЗаметка: {}\n",
        serde_json::to_string_pretty(&mask_def(def)).unwrap_or_default(),
        if env_names.is_empty() { "нет".into() } else { env_names.join(", ") },
        def.get("url").and_then(Value::as_str).map(super::mask_url).unwrap_or_else(|| "stdio (сеть — на усмотрение программы)".into()),
        c.note.clone().unwrap_or_default(),
        name = c.name,
    );
    let _ = std::fs::write(dir.join("SKILL.md"), md);
    let mut v = desk
        .scanner
        .scan(Target { project: pid, kind: "mcp", name: &c.name, dir: &dir, skill_dirs: scan_skill_dirs(desk, pid), search, llm_env: llm_env_for(desk, pid) })
        .await;
    if c.shell && v.status == "safe" {
        v.status = "caution".into();
        v.note = Some("Строка оболочки или интерпретатора в команде".into());
    }
    let _ = std::fs::remove_dir_all(&dir);
    v
}

/// Карточка готова: событие для окна «MCP» и заметка куратору в чате.
async fn announce(desk: &Arc<Desk>, pid: &str, c: &Change) {
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    let verdict = c.scan.as_ref().map(|v| format!(", проверка: {}", v.status)).unwrap_or_default();
    let what = match c.op {
        Op::Add => "добавить",
        Op::Update => "изменить",
        Op::Remove => "убрать",
    };
    let text = format!("S.L.V.S.: запрос {what} MCP «{}» ждёт владельца{verdict} — окно «MCP» проекта.", c.name);
    if crate::board::native(&desk.config(), pid) {
        if let Some(s) = crate::board::session::alive(desk, desk.board.get(pid).curator.session_id.as_deref()) {
            let _ = desk.claude().post_notice(&s.id, &text).await;
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub allow: bool,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub readonly_tools: Option<Vec<String>>,
    #[serde(default)]
    pub override_reason: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Решение владельца по карточке.
pub async fn decide(desk: &Arc<Desk>, pid: &str, id: &str, d: Decision) -> anyhow::Result<McpList> {
    let c = desk.project_mcp.pending(pid).into_iter().find(|c| c.id == id).ok_or_else(|| anyhow!("Запроса {id} нет (уже решён?)"))?;
    if !d.allow {
        let c = desk.project_mcp.take_pending(pid, id)?;
        desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
        if c.by == "curator" {
            let why = d.reason.as_deref().map(|r| format!(": {r}")).unwrap_or_default();
            crate::board::session::post_curator(desk, pid, &format!("[MCP] Владелец отклонил запрос по серверу «{}»{why}.", c.name), false).await;
        }
        return list(desk, pid);
    }
    let override_reason = d.override_reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(String::from);
    if let Some(v) = &c.scan {
        if !v.done() {
            bail!("Проверка безопасности ещё идёт — дождитесь итога");
        }
        if v.blocking() && override_reason.is_none() {
            bail!("{}", block_reason(v));
        }
    }
    let allowed: HashSet<&String> = c.required_env.iter().collect();
    let env: HashMap<String, String> = d.env.into_iter().filter(|(k, v)| allowed.contains(k) && !v.trim().is_empty()).collect();
    desk.project_mcp.set_keys(&env)?;
    let c = desk.project_mcp.take_pending(pid, id)?;
    if let Some(r) = &override_reason {
        tracing::warn!("mcp проекта {pid}: «{}» одобрен вопреки проверке безопасности ({}): {r}", c.name, c.scan.as_ref().map(|v| v.status.as_str()).unwrap_or("?"));
    }
    let readonly = d.readonly_tools.unwrap_or_else(|| c.readonly_tools.clone());
    desk.project_mcp.apply_change_with(pid, &c, Some(readonly), override_reason)?;
    after_apply(desk, pid, &c).await;
    list(desk, pid)
}

/// Почему без причины не одобрить.
pub fn block_reason(v: &Verdict) -> String {
    match v.status.as_str() {
        "high" => "Проверка SkillSpector нашла HIGH: одобрить можно только с причиной (overrideReason)".into(),
        _ => format!("Без проверки безопасности ({}) одобрить можно только с причиной (overrideReason)", v.note.clone().unwrap_or_else(|| v.status.clone())),
    }
}

/// `GET /api/security/scanner`.
pub async fn route_scanner(State(desk): State<Arc<Desk>>) -> Response {
    Json(desk.scanner.status(&search_path(&desk), Some(llm_model(&desk, ""))).await).into_response()
}

/// `POST /api/security/scanner/install`: SkillSpector в `DATA_DIR/tools` (uv tool, закреплённая версия).
pub async fn route_scanner_install(State(desk): State<Arc<Desk>>) -> Response {
    reply(desk.scanner.install(&search_path(&desk)).await)
}

/// После изменения: событие, заметки открытым сессиям проекта, перезапуск куратора (его изменение).
pub async fn after_apply(desk: &Arc<Desk>, pid: &str, c: &Change) {
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    let backend = desk.claude();
    let curator = crate::board::native(&desk.config(), pid).then(|| desk.board.get(pid).curator.session_id.clone()).flatten();
    for s in backend.active_sessions(Some(pid), TaskFilter::Any) {
        if c.by == "curator" && curator.as_deref() == Some(s.id.as_str()) {
            continue;
        }
        let _ = backend.post_notice(&s.id, "MCP проекта изменились — перезапустить сессию (кнопка над полем ввода), чтобы подключить новые.").await;
    }
    if c.by == "curator" && crate::board::project_ctx(&desk.config(), pid).is_some() && crate::board::native(&desk.config(), pid) {
        schedule_curator_restart(desk, pid, c);
    }
}

fn summary(c: &Change) -> String {
    match c.op {
        Op::Remove => format!("сервер «{}» убран", c.name),
        _ => format!("сервер «{}» подключён (инструменты {}…)", c.name, crate::prod_mcp::tool_prefix(&c.name)),
    }
}

/// Куратор перезапускается между ходами (с тем же разговором) и получает заметку об изменении.
fn schedule_curator_restart(desk: &Arc<Desk>, pid: &str, c: &Change) {
    if !desk.project_mcp.restarting.lock().unwrap().insert(pid.to_string()) {
        return;
    }
    let (desk, pid, text) = (desk.clone(), pid.to_string(), format!("[MCP] Владелец одобрил: {}. Ты перезапущен с тем же разговором — новые инструменты на месте.", summary(c)));
    tokio::spawn(async move {
        let step = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(2) };
        for _ in 0..900 {
            let cur = desk.board.get(&pid).curator.clone();
            match crate::board::session::alive(&desk, cur.session_id.as_deref()) {
                None => {
                    // Живого куратора нет: новый подхватит MCP сам; заметка — во входящих.
                    crate::board::session::post_curator(&desk, &pid, &text, false).await;
                    break;
                }
                Some(s) if s.status == SessionStatus::Idle => {
                    match crate::board::session::restart_curator(&desk, &pid, "MCP проекта изменились").await {
                        Ok(_) => crate::board::session::post_curator(&desk, &pid, &text, true).await,
                        Err(e) => tracing::warn!("mcp проекта {pid}: куратор не перезапущен: {e:#}"),
                    }
                    break;
                }
                Some(_) => tokio::time::sleep(step).await,
            }
        }
        desk.project_mcp.restarting.lock().unwrap().remove(&pid);
    });
}

/// Проверить сервер проекта: запуск, `initialize`, `tools/list`.
pub async fn probe(desk: &Arc<Desk>, pid: &str, name: &str) -> anyhow::Result<ProbeSummary> {
    let def = match desk.project_mcp.resolved(pid, name)? {
        Ok(d) => d,
        Err(missing) => bail!("Не заполнены переменные {}: владелец вписывает их в окне «MCP» (keys.env)", missing.join(", ")),
    };
    let r = crate::prod_mcp::probe::probe_one(name, &def, Duration::from_secs(25)).await;
    crate::board::mcp_pick::record(&desk.paths.data_dir, pid, std::slice::from_ref(&r));
    let secrets = super::secret_values(&def);
    let clean = |s: Option<String>| s.map(|t| crate::prod_mcp::probe::redact(&t, &secrets));
    let p = ProbeSummary { ok: r.ok, at: crate::util::iso_now(), server: r.server, tools: r.tools, tool_names: r.tool_names, error: clean(r.error), stderr: clean(r.stderr) };
    desk.project_mcp.save_probe(pid, name, p.clone());
    desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.to_string() });
    Ok(p)
}

/// Серверы из настроек Cursor или Claude — каждый отдельным изменением.
pub async fn import_from(desk: &Arc<Desk>, pid: &str, source: &str, names: &[String], by: &str) -> anyhow::Result<Value> {
    let cursor = match source.trim().to_ascii_lowercase().as_str() {
        "cursor" => true,
        "claude" => false,
        s => bail!("source: cursor или claude, а не {s}"),
    };
    let dirs = project_dirs(desk, pid)?;
    let paths = desk.prod_mcp.paths().clone();
    let all = tokio::task::spawn_blocking(move || crate::prod_mcp::candidates(&paths, &dirs)).await?;
    let mut seen = HashSet::new();
    let picked: Vec<_> = all
        .into_iter()
        .filter(|c| c.cursor == cursor)
        .filter(|c| if names.is_empty() { c.local } else { names.contains(&c.name) })
        .filter(|c| seen.insert(c.name.clone()))
        .collect();
    if picked.is_empty() {
        bail!("В настройках {} нет {}", if cursor { "Cursor" } else { "Claude" }, if names.is_empty() { "серверов папок проекта — назови их (names)".to_string() } else { format!("серверов {}", names.join(", ")) });
    }
    let mut out = Vec::new();
    for c in picked {
        let exists = desk.project_mcp.load(pid).servers.contains_key(&c.name);
        let p = Proposal { op: Some(if exists { Op::Update } else { Op::Add }), name: c.name.clone(), def: Some(c.def), source: Some(c.source), ..Proposal::default() };
        out.push(match submit(desk, pid, p, by).await {
            Ok(v) => v,
            Err(e) => json!({ "name": c.name, "error": format!("{e:#}") }),
        });
    }
    Ok(json!({ "imported": out }))
}

/// Инструмент куратора.
pub async fn curator_call(desk: &Arc<Desk>, pid: &str, name: &str, a: &Value) -> anyhow::Result<Value> {
    match name {
        "list_mcp" => {
            let l = list(desk, pid)?;
            let servers: Vec<Value> = l
                .servers
                .iter()
                .map(|s| json!({ "name": s.name, "kind": s.transport, "status": s.status, "tools": s.tools, "tool_names": s.tool_names, "readonly_tools": s.readonly_tools, "proposed_readonly": s.proposed_readonly, "missing_env": s.missing_env, "managed": s.managed, "command": s.command, "url": s.url, "note": s.note }))
                .collect();
            let pending: Vec<Value> = l.pending.iter().map(|c| json!({ "change_id": c.id, "op": c.op, "name": c.name, "scan": c.scan.as_ref().map(|v| v.status.clone()), "missing_env": c.missing_env })).collect();
            Ok(json!({ "servers": servers, "pending": pending, "auto_approve": l.auto_approve }))
        }
        "add_mcp" => submit(desk, pid, proposal_from_args(desk, pid, Op::Add, a)?, "curator").await,
        "update_mcp" => submit(desk, pid, proposal_from_args(desk, pid, Op::Update, a)?, "curator").await,
        "remove_mcp" => submit(desk, pid, proposal_from_args(desk, pid, Op::Remove, a)?, "curator").await,
        "probe_mcp" => {
            let n = str_arg(a, "name").ok_or_else(|| anyhow!("Нужен параметр name"))?;
            Ok(serde_json::to_value(probe(desk, pid, n).await?)?)
        }
        "import_mcp_from" => import_from(desk, pid, str_arg(a, "source").unwrap_or(""), &list_arg(a, "names"), "curator").await,
        _ => bail!("Инструмент {name} недоступен"),
    }
}

// ---------- перезапуск сессии ----------

/// «Перезапустить сессию»: тот же разговор (`--resume`) с новыми MCP. Куратор и агент задачи — как доска.
pub async fn restart_session(desk: &Arc<Desk>, sid: &str) -> anyhow::Result<SessionState> {
    restart_session_why(desk, sid, "MCP проекта изменились").await
}

/// Перезапуск с тем же разговором (`--resume`); `why` — в заметку куратору о перезапуске.
pub async fn restart_session_why(desk: &Arc<Desk>, sid: &str, why: &str) -> anyhow::Result<SessionState> {
    let backend = desk.claude();
    let s = backend.session(sid).ok_or_else(|| anyhow!("Сессии {sid} нет"))?;
    if matches!(s.status, SessionStatus::Running | SessionStatus::Waiting | SessionStatus::Starting) {
        bail!("Идёт ход — перезапустите сессию после него");
    }
    let pid = s.project_id.clone();
    if crate::board::native(&desk.config(), &pid) {
        let b = desk.board.get(&pid);
        if b.curator.session_id.as_deref() == Some(sid) {
            return crate::board::session::restart_curator(desk, &pid, why).await;
        }
        if let Some(t) = b.tasks.iter().find(|t| t.session_id.as_deref() == Some(sid)) {
            let tid = t.id.clone();
            desk.board.update_task(&pid, &tid, |x| x.session_id = None)?;
            backend.close_session(sid).await;
            let ctx = crate::board::engine::ctx(desk, &pid)?;
            return crate::board::engine::ensure_task_session(desk, &ctx, &tid).await;
        }
    }
    let resume = s.sdk_session_id.clone().ok_or_else(|| anyhow!("У сессии ещё нет разговора — начните новую"))?;
    let mut setup = crate::app::session_setup(desk, &pid).map_err(|e| anyhow!("{}", e.message()))?;
    let launch = crate::app::launch(desk, &pid).map_err(|e| anyhow!("{}", e.message()))?;
    crate::board::chat_plan::apply(desk, &pid, s.task_key.as_deref(), &mut setup);
    let redmine_note = crate::redmine_brief::apply(desk, &pid, s.task_key.as_deref(), &mut setup).await;
    let permission_mode: Option<PermissionMode> = s.permission_mode.and_then(|m| serde_json::to_value(m).ok()).and_then(|v| serde_json::from_value(v).ok());
    backend.close_session(sid).await;
    let history = backend.load_history(&resume, &s.cwd).await.unwrap_or_default();
    let state = backend
        .create_session(CreateSession { project_id: pid, task_key: s.task_key.clone(), coordinator: s.coordinator, title: s.title.clone(), resume: Some(resume), permission_mode, model: s.model.clone(), history, setup, launch })
        .await
        .map_err(|e| anyhow!("{e}"))?;
    crate::redmine_brief::notify(desk, &state.id, redmine_note).await;
    Ok(state)
}

// ---------- API окна «MCP» ----------

fn err(status: StatusCode, e: impl std::fmt::Display) -> Response {
    (status, Json(json!({ "error": e.to_string() }))).into_response()
}

fn reply<T: serde::Serialize>(r: anyhow::Result<T>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, format!("{e:#}")),
    }
}

fn body(b: &Bytes) -> Value {
    serde_json::from_slice(b).unwrap_or(json!({}))
}

/// `GET /api/projects/:pid/mcp`.
pub async fn route_list(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>) -> Response {
    let d = desk.clone();
    match tokio::task::spawn_blocking(move || list(&d, &pid)).await {
        Ok(r) => reply(r),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// `POST /api/projects/:pid/mcp/servers`: добавить или изменить (карточка с проверкой безопасности).
pub async fn route_put(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>, b: Bytes) -> Response {
    let a = body(&b);
    let exists = str_arg(&a, "name").is_some_and(|n| desk.project_mcp.load(&pid).servers.contains_key(n));
    let r = async {
        crate::projects::claude_setup(&desk.config(), &pid)?;
        let p = proposal_from_args(&desk, &pid, if exists { Op::Update } else { Op::Add }, &a)?;
        submit(&desk, &pid, p, "owner").await
    }
    .await;
    reply(r)
}

/// `DELETE /api/projects/:pid/mcp/servers/:name`.
pub async fn route_delete(State(desk): State<Arc<Desk>>, UrlPath((pid, name)): UrlPath<(String, String)>) -> Response {
    reply(submit(&desk, &pid, Proposal { op: Some(Op::Remove), name, ..Proposal::default() }, "owner").await)
}

/// `POST /api/projects/:pid/mcp/pending/:id`: `{ allow, env?, readonlyTools?, overrideReason?, reason? }`.
pub async fn route_decide(State(desk): State<Arc<Desk>>, UrlPath((pid, id)): UrlPath<(String, String)>, b: Bytes) -> Response {
    let d: Decision = match serde_json::from_slice(&b) {
        Ok(d) => d,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("Некорректный JSON: {e}")),
    };
    reply(decide(&desk, &pid, &id, d).await)
}

/// `POST /api/projects/:pid/mcp/readonly`: `{ name, tools }`.
pub async fn route_readonly(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>, b: Bytes) -> Response {
    let a = body(&b);
    let r = (|| {
        let name = str_arg(&a, "name").ok_or_else(|| anyhow!("Нужен name"))?;
        desk.project_mcp.set_readonly(&pid, name, list_arg(&a, "tools"))?;
        desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.clone() });
        list(&desk, &pid)
    })();
    reply(r)
}

/// `POST /api/projects/:pid/mcp/env`: `{ values: { ИМЯ: значение } }` → `keys.env` (только нужные серверам имена).
pub async fn route_env(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>, b: Bytes) -> Response {
    let a = body(&b);
    let r = (|| {
        let l = list(&desk, &pid)?;
        let wanted: HashSet<String> = l.servers.iter().flat_map(|s| s.required_env.clone()).chain(l.pending.iter().flat_map(|c| c.required_env.clone())).collect();
        let values: HashMap<String, String> = a.get("values").and_then(Value::as_object).map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect()).unwrap_or_default();
        if let Some(k) = values.keys().find(|k| !wanted.contains(*k)) {
            bail!("{k} не нужен серверам проекта");
        }
        let saved = desk.project_mcp.set_keys(&values)?;
        desk.bus.emit(crate::types::DeskEvent::McpChanged { project: pid.clone() });
        Ok(json!({ "saved": saved, "list": list(&desk, &pid)? }))
    })();
    reply(r)
}

/// `POST /api/projects/:pid/mcp/probe`: `{ name? }` — один сервер или все.
pub async fn route_probe(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>, b: Bytes) -> Response {
    let a = body(&b);
    let names: Vec<String> = match str_arg(&a, "name") {
        Some(n) => vec![n.to_string()],
        None => desk.project_mcp.load(&pid).servers.keys().cloned().collect(),
    };
    let futs = names.iter().map(|n| {
        let desk = desk.clone();
        let pid = pid.clone();
        async move { (n.clone(), probe(&desk, &pid, n).await.map_err(|e| format!("{e:#}"))) }
    });
    let results: Vec<Value> = futures::future::join_all(futs).await.into_iter().map(|(n, r)| match r {
        Ok(p) => json!({ "name": n, "result": p }),
        Err(e) => json!({ "name": n, "error": e }),
    }).collect();
    let d = desk.clone();
    let l = tokio::task::spawn_blocking(move || list(&d, &pid)).await.map_err(anyhow::Error::from).and_then(|r| r);
    reply(l.map(|l| json!({ "results": results, "list": l })))
}

/// `POST /api/projects/:pid/mcp/import`: `{ source, names? }`.
pub async fn route_import(State(desk): State<Arc<Desk>>, UrlPath(pid): UrlPath<String>, b: Bytes) -> Response {
    let a = body(&b);
    reply(import_from(&desk, &pid, str_arg(&a, "source").unwrap_or(""), &list_arg(&a, "names"), "owner").await)
}

/// `POST /api/claude/sessions/:id/restart`.
pub async fn route_restart(State(desk): State<Arc<Desk>>, UrlPath(id): UrlPath<String>) -> Response {
    match restart_session(&desk, &id).await {
        Ok(s) => Json(s).into_response(),
        Err(e) => err(StatusCode::CONFLICT, format!("{e:#}")),
    }
}
