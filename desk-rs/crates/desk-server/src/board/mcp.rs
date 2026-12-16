//! MCP-сервер своей доски для сессий панели: `POST /mcp/board` (Streamable HTTP, ответы обычным
//! JSON), только с 127.0.0.1 и с токеном сессии (`Authorization: Bearer …` из её `--mcp-config`).
//! Токен говорит, кто вызывает: куратор проекта или агент задачи — у них разные инструменты.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::{json, Value};

use crate::Desk;

use super::engine::{self, NewTask};
use super::session::{self, post_curator};
use super::store::{self, Grant};
use super::{actions, Caller, Role};

pub(crate) const PROTOCOL: &str = "2025-06-18";
/// Окно счёта сообщений между двумя агентами.
const PEER_WINDOW: Duration = Duration::from_secs(600);
/// Дольше ответа куратора в `ask_curator` не ждём.
const MAX_WAIT: u64 = 600;
/// Служебное поле результата: картинки, которые уходят модели блоками `image` (не текстом).
pub(crate) const IMAGES_KEY: &str = "_images";

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": props, "required": required } })
}

fn s(d: &str) -> Value {
    json!({ "type": "string", "description": d })
}
fn arr(d: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": d })
}

pub fn curator_tools() -> Vec<Value> {
    let id = || s("task id or number (12, #12)");
    let effort = || s("low|medium|high|xhigh|max");
    let mut tools = vec![
        tool("list_tasks", "Board tasks in queue order (active first, then priority), one line each: #N id column/phase %, priority, size, model·effort, title, why it stands, open deps, wait, touches, report.", super::mcp_out::list_props(), &[]),
        tool("get_task", "One task: description, acceptance, branch, worktree, recent history, quality gates.", json!({ "task_id": id(), "verbose": { "type": "boolean", "description": "all fields and full texts" } }), &["task_id"]),
        tool(
            "create_task",
            "Create a task in Backlog; the agent gets title, description and file copies.",
            json!({
                "title": s("what to do, briefly"), "description": s("details, data"),
                "acceptance": s("«готово, когда…», verifiable items"),
                "model": s("CLIProxy model id, \"auto\" (router) or empty (board default)"), "effort": effort(),
                "deps": arr("tasks that must be Done first"), "repo": s("repository (multi-repo projects)"),
                "attachments": arr("absolute file paths"),
                "peers": arr("tasks the agent may message"), "start": s("planning | running: start at once"),
                "priority": s("urgent | high | normal (default) | low"),
                "redmine": { "type": "integer", "description": "Redmine issue: the agent gets its text and comments" },
                "budget": { "type": "number", "description": "budget in $ (default: project budget)" },
                "size": s("S | M | L; S (1–2 files) may skip Planning"),
                "mcp": arr("agent MCP servers: names, \"auto\" (default) or \"all\"")
            }),
            &["title"],
        ),
        tool("start_task", "Start a Backlog task.", json!({ "task_id": id(), "phase": s("planning (default) | running"), "model": s("model for this run"), "effort": effort() }), &["task_id"]),
        tool(
            "move_task",
            "Card transition: move_to_planning, move_to_running, move_to_review, move_forward, move_to_done, move_to_done_and_merge (git policy + quality gates; a slow gate replies pending and posts the result as a [доска] note — do not repeat), resume, escalate_to_user.",
            json!({ "task_id": id(), "action": s("action"), "model": s("model for the run"), "effort": effort(), "skip_gate": { "type": "boolean", "description": "merge without gates: the owner decides" } }),
            &["task_id", "action"],
        ),
        tool("next_effort", "Your effort for the next turn, then board default.", json!({ "level": effort(), "sticky": { "type": "boolean", "description": "keep it" } }), &["level"]),
        tool("send_to_task", "Message a task agent: delivered between its turns, straight into a waiting ask_curator, or with the next phase if queued.", json!({ "task_id": id(), "message": s("text"), "attachments": arr("files") }), &["task_id", "message"]),
        tool(
            "read_task_output",
            "The agent's last replies (tail, clipped) and phase status.",
            json!({ "task_id": id(), "limit": { "type": "integer", "description": "items, default 6" }, "full": { "type": "boolean", "description": "unclipped texts" } }),
            &["task_id"],
        ),
        tool(
            "create_task_note",
            "Obsidian note of a Redmine task and a «План работ» line, like the «Создать заметку» button.",
            json!({ "redmine": { "type": "integer", "description": "Redmine issue" }, "title": s("default: issue subject"), "repos": arr("affected repositories"), "branch": s("task branch"), "add_to_plan": { "type": "boolean", "description": "default true" } }),
            &["redmine"],
        ),
        tool("open_pr", "Push the task branch and open a PR/MR; the owner confirms via a card.", json!({ "task_id": id() }), &["task_id"]),
        tool("cancel_task", "Stop the task agent (turn interrupted, session closed).", json!({ "task_id": id() }), &["task_id"]),
        tool("delete_task", "Delete the task (the branch stays).", json!({ "task_id": id() }), &["task_id"]),
        tool("allow_talk", "Let two tasks talk (read output or message); revoke removes.", json!({ "task_a": id(), "task_b": s("id or *"), "mode": s("read | message"), "revoke": { "type": "boolean" } }), &["task_a", "task_b"]),
        tool(
            "set_priority",
            "Set priority and queue place.",
            json!({ "task_id": id(), "level": s("urgent | high | normal | low"), "before": s("same-level task to go before (default: end of level)") }),
            &["task_id", "level"],
        ),
        tool("freeze_task", "Freeze (agent stops, not queued) or unfreeze (frozen: false re-queues).", json!({ "task_id": id(), "frozen": { "type": "boolean" } }), &["task_id"]),
        tool(
            "take_task",
            "Do the task yourself: the agent stops and is not queued; finish with move_to_done. take: false hands it back.",
            json!({ "task_id": id(), "take": { "type": "boolean" } }),
            &["task_id"],
        ),
        tool("get_notifications", "Board notes that did not wake you (clears them).", json!({}), &[]),
        tool(
            "send_telegram",
            "Message the owner in Telegram (project prefix, quiet hours respected); replies come back marked «[из Telegram]». While the owner is at the panel it is not sent (answer in the chat instead).",
            json!({ "text": s("Markdown"), "path": s("image or file to attach"), "owner_asked": { "type": "boolean", "description": "true only when the owner explicitly asked to be messaged in Telegram: sends even while they are at the panel" } }),
            &["text"],
        ),
        tool(
            "answer_permission",
            "Answer an agent's permission request («запрос <id>» note); unanswered ones go to the owner. Dangerous (ОПАСНО): allow only with a reason. Agent question (AskUserQuestion): allow with answers.",
            json!({ "task_id": id(), "request_id": s("from the note"), "decision": s("allow | deny | escalate (to the owner)"), "reason": s("for the agent or the owner; required to allow a dangerous request"), "answers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "AskUserQuestion: question text → answer" } }),
            &["task_id", "request_id", "decision"],
        ),
    ];
    tools.extend(super::memory::tools());
    tools.extend(super::budget::curator_tools());
    tools.extend(crate::shared_files::tools());
    tools.push(crate::secret_files::tool());
    tools.extend(crate::project_mcp::ops::curator_tools());
    tools.extend(crate::project_skills::curator_tools());
    tools.extend(super::mcp_pick::curator_tools());
    tools.extend(super::rules_review::curator_tools());
    tools.extend(super::wake_subs::curator_tools());
    crate::ext::curator_tools(&mut tools);
    tools
}

/// Инструменты доски у обычного чата проекта (`Role::Chat`).
/// Те же действия, что кнопки карточки доски (`actions.rs`); удалить задачу чат не может.
pub const CHAT_BOARD_TOOLS: [&str; 10] =
    ["list_tasks", "get_task", "create_task", "start_task", "move_task", "set_priority", "freeze_task", "cancel_task", "open_pr", "create_task_note"];

/// Обычный чат проекта: файлы владельцу и, если у проекта своя доска, — посмотреть её и завести задачу.
pub fn chat_tools(desk: &Desk, pid: &str) -> Vec<Value> {
    let mut tools = crate::shared_files::tools();
    tools.push(crate::secret_files::tool());
    if super::native(&desk.config(), pid) {
        let redmine = desk.config().project(pid).is_some_and(|p| p.redmine);
        let shown = |n: &str| CHAT_BOARD_TOOLS.contains(&n) && (redmine || n != "create_task_note");
        tools.extend(curator_tools().into_iter().filter(|t| t["name"].as_str().is_some_and(shown)).map(|mut t| {
            if t["name"] == "create_task" {
                t["description"] = json!("Create a task in Backlog; the owner or the curator starts it.");
                if let Some(p) = t["inputSchema"]["properties"].as_object_mut() {
                    p.remove("start");
                    p.remove("peers");
                }
            }
            t
        }));
    } else if desk.config().project(pid).is_some_and(|p| p.redmine) {
        // Заметка задачи Redmine (кнопка «Создать заметку») — и без своей доски.
        tools.extend(curator_tools().into_iter().filter(|t| t["name"] == "create_task_note"));
    }
    tools
}

/// Задача из аргументов `create_task`.
pub(crate) fn new_task(a: &Value, source: &str) -> anyhow::Result<NewTask> {
    Ok(NewTask {
        title: need(a, "title")?.to_string(),
        description: str_arg(a, "description").unwrap_or("").to_string(),
        acceptance: str_arg(a, "acceptance").unwrap_or("").to_string(),
        mcp: list_arg(a, "mcp"),
        files: list_arg(a, "attachments"),
        deps: list_arg(a, "deps").into_iter().chain(list_arg(a, "referenced_tasks")).collect(),
        repo: str_arg(a, "repo").map(String::from),
        model: str_arg(a, "model").map(String::from),
        effort: effort_arg(a)?,
        source: source.into(),
        redmine: redmine_arg(a),
        peers: list_arg(a, "peers"),
        priority: match str_arg(a, "priority") {
            Some(p) => store::Priority::parse(p).ok_or_else(|| anyhow!("priority: urgent, high, normal или low"))?,
            None => store::Priority::Normal,
        },
        budget: super::budget::parse_args(a).0,
        size: super::budget::parse_args(a).1,
        ext: crate::ext::new_task(a, source),
        ..NewTask::default()
    })
}

/// Уровень рассуждения из аргумента `effort`: пусто — `None` (уровень доски), неизвестный — ошибка.
pub(crate) fn effort_arg(a: &Value) -> anyhow::Result<Option<String>> {
    match str_arg(a, "effort").map(str::trim).filter(|e| !e.is_empty()) {
        None => Ok(None),
        Some(e) => crate::models::effort::level(e).map(|l| Some(l.to_string())).ok_or_else(|| anyhow!("effort: low, medium, high, xhigh или max")),
    }
}

/// `effort` в `start_task`/`move_task`: уровень задачи с этого запуска (фаза с другим уровнем —
/// перезапуск с `--resume` на границе фазы).
fn set_effort_arg(desk: &Desk, pid: &str, a: &Value) -> anyhow::Result<()> {
    if let Some(e) = effort_arg(a)? {
        let id = need(a, "task_id")?;
        desk.board.update_task(pid, id, |t| t.effort = Some(e))?;
    }
    Ok(())
}

/// Номер Redmine задачи: параметр `redmine` (12345 или «#12345»), иначе по заголовку `#12345 …` или
/// строке `Redmine #12345` в описании (как у «На доску»). Учитывается только у проектов с Redmine.
fn redmine_arg(a: &Value) -> Option<i64> {
    let explicit = match a.get("redmine") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    };
    explicit.or_else(|| crate::redmine_board::redmine_in(str_arg(a, "title").unwrap_or(""), str_arg(a, "description"))).filter(|n| *n > 0)
}

pub fn task_tools() -> Vec<Value> {
    let mut tools = vec![
        tool(
            "ask_curator",
            "Question to the curator, in English. wait_secs > 0 waits for the answer here (max 600), otherwise it comes as a message.",
            json!({ "text": s("question"), "attachments": arr("files"), "wait_secs": { "type": "integer", "description": "seconds to wait here for the answer (max 600); 0 or omitted — the answer comes later as a message" } }),
            &["text"],
        ),
        tool(
            "report",
            "News or summary to the curator, in English; no answer awaited.",
            json!({ "text": s("done and next"), "files": arr("absolute paths: screenshots, logs (the curator sees images)"), "lessons": arr("final report: 1–3 project lessons for future agents") }),
            &["text"],
        ),
        tool("list_peers", "Tasks you may talk to.", json!({}), &[]),
        tool("message_peer", "Message another task's agent (if allowed).", json!({ "task_id": s("task id"), "text": s("text"), "files": arr("files") }), &["task_id", "text"]),
        tool(
            "read_peer_output",
            "Another task's last replies (if allowed).",
            json!({ "task_id": s("task id"), "limit": { "type": "integer", "description": "items, default 6" }, "full": { "type": "boolean", "description": "unclipped texts" } }),
            &["task_id"],
        ),
    ];
    tools.extend(super::memory::tools());
    tools.extend(crate::shared_files::tools());
    tools.push(crate::secret_files::tool());
    tools.extend(super::mcp_pick::task_tools());
    tools
}

pub(crate) fn str_arg<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}
pub(crate) fn list_arg(a: &Value, k: &str) -> Vec<String> {
    match a.get(k) {
        Some(Value::Array(v)) => v.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) => s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => vec![],
    }
}
pub(crate) fn need<'a>(a: &'a Value, k: &str) -> anyhow::Result<&'a str> {
    str_arg(a, k).ok_or_else(|| anyhow!("Нужен параметр {k}"))
}

/// Ссылки на задачи в аргументах: номер («12», «#12») → id задачи (id остаётся как есть).
pub fn resolve_refs(b: &store::BoardFile, a: &Value) -> Value {
    let mut a = a.clone();
    let one = |v: &mut Value| {
        if let Some(s) = v.as_str() {
            if let Some(t) = b.resolve(s) {
                *v = Value::String(t.id.clone());
            }
        }
    };
    for k in ["task_id", "task_a", "task_b", "before"] {
        if let Some(v) = a.get_mut(k) {
            one(v);
        }
    }
    for k in ["deps", "referenced_tasks", "peers"] {
        match a.get_mut(k) {
            Some(Value::Array(list)) => list.iter_mut().for_each(one),
            Some(v @ Value::String(_)) => {
                let parts: Vec<Value> = v.as_str().unwrap_or("").split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).map(|p| Value::String(b.resolve(p).map(|t| t.id.clone()).unwrap_or_else(|| p.to_string()))).collect();
                *v = Value::Array(parts);
            }
            _ => {}
        }
    }
    a
}

pub(crate) fn task_summary(b: &store::BoardFile, t: &store::Task) -> Value {
    json!({
        "id": t.id, "number": t.number, "title": t.title, "status": t.status, "phase_status": t.phase_status, "pending_phase": t.pending_phase,
        "blocked_reason": t.blocked_reason, "deps": t.deps, "deps_satisfied": b.deps_done(t), "repo": t.repo_name,
        "branch": t.branch, "pr_url": t.pr_url, "priority": t.priority.as_str(), "order": t.order, "frozen": t.frozen, "curator": t.curator, "dormant": b.dormant(t), "last_report": t.last_report.as_deref().map(|r| store::clip(r, 400)),
    })
}

/// `list_tasks`: задачи доски по приоритету (куратор, чат, внешний агент). По умолчанию — строка на
/// задачу без Done (`mcp_out::list_text`); `verbose` — прежний JSON с полями задач под тот же фильтр.
pub(crate) fn list_tasks(desk: &Desk, pid: &str, a: &Value) -> anyhow::Result<Value> {
    let o = super::mcp_out::ListOpts::parse(a)?;
    let b = desk.board.get(pid);
    // Процент — тот же, что на карточке и странице задач (`engine::progress`).
    let progress = super::engine::progress(desk, pid);
    if !o.verbose {
        return Ok(Value::String(super::mcp_out::list_text(&b, &o, |id| progress.get(id).map(|p| p.percent), &desk.task_models.project(pid).tasks)));
    }
    let (shown, cut) = super::mcp_out::pick(b.sorted(), &o);
    let tasks: Vec<Value> = shown
        .into_iter()
        .map(|t| {
            let mut v = task_summary(&b, t);
            super::schedule::summary(&mut v, t);
            v["percent"] = json!(progress.get(&t.id).map(|p| p.percent));
            v
        })
        .collect();
    Ok(json!({ "tasks": tasks, "more": cut }))
}

/// `get_task`: задача целиком. По умолчанию без служебных полей сессии, история — последние 10
/// записей, тексты и итог проверок обрезаны; `verbose` — всё, история — последние 30.
pub(crate) fn get_task(desk: &Desk, pid: &str, id: &str, verbose: bool) -> anyhow::Result<Value> {
    let t = desk.board.task(pid, id)?;
    let mut v = serde_json::to_value(&t)?;
    let p = super::engine::progress(desk, pid).remove(&t.id);
    v["percent"] = json!(p.as_ref().map(|p| p.percent));
    v["model"] = json!(desk.task_models.project(pid).tasks.get(&t.id));
    v["progressSource"] = json!(p.as_ref().map(|p| p.source.clone()));
    // Память и CPU живого агента: cgroup на Linux, иначе — память дерева по сторожу (`desk_claude::watchdog`).
    if let Some(pid) = t.session_id.as_deref().and_then(|s| desk.claude().pid(s)) {
        if let Some(u) = desk_claude::cgroup::usage(pid).filter(|u| u.cgroup.contains("slvs-task-")) {
            v["resources"] = json!(u);
        } else if let Some(mb) = desk_claude::watchdog::used_mb(pid) {
            v["resources"] = json!({ "memoryMb": mb });
        }
    }
    if let Some(h) = v.get_mut("history").and_then(Value::as_array_mut) {
        let n = h.len();
        h.drain(..n.saturating_sub(if verbose { 30 } else { 10 }));
        if !verbose {
            for e in h.iter_mut() {
                if let Some(s) = e["text"].as_str() {
                    e["text"] = json!(store::clip(s, 300));
                }
            }
        }
    }
    if !verbose {
        compact_task(&mut v);
    }
    Ok(v)
}

/// `get_task` без `verbose`: служебное — прочь, длинное — короче (полное — `verbose: true`).
fn compact_task(v: &mut Value) {
    let Some(o) = v.as_object_mut() else { return };
    for k in ["sessionId", "sdkSessionId", "sdkModel", "launchedModel", "mcpSet", "agtx", "agtxRef", "order", "heldMessages"] {
        o.remove(k);
    }
    o.retain(|_, x| !x.is_null());
    if let Some(r) = o.get("lastReport").and_then(Value::as_str) {
        let r = store::clip(r, 1500);
        o.insert("lastReport".into(), json!(r));
    }
    for k in ["touched", "touches"] {
        if let Some(list) = o.get_mut("sched").and_then(|s| s.get_mut(k)).and_then(Value::as_array_mut) {
            if list.len() > 20 {
                let n = list.len();
                list.truncate(20);
                list.push(json!(format!("… ещё {}", n - 20)));
            }
        }
    }
    // Проверки качества: без команд, хвост вывода — только у упавших.
    if let Some(checks) = o.get_mut("quality").and_then(|q| q.get_mut("checks")).and_then(Value::as_array_mut) {
        for c in checks.iter_mut() {
            if let Some(c) = c.as_object_mut() {
                let ok = c.get("ok").and_then(Value::as_bool).unwrap_or(true);
                c.remove("command");
                c.remove("timedOut");
                match c.get("tail").and_then(Value::as_str).filter(|_| !ok) {
                    Some(t) => {
                        let t = super::mcp_out::clip_tail(t, 600);
                        c.insert("tail".into(), json!(t));
                    }
                    None => {
                        c.remove("tail");
                    }
                }
            }
        }
    }
    o.insert("more".into(), json!("verbose: true — all fields, full texts, 30 history entries"));
}

/// Вызов инструмента от имени `caller`.
pub async fn call(desk: &Arc<Desk>, caller: &Caller, name: &str, a: &Value) -> anyhow::Result<Value> {
    let pid = caller.project.as_str();
    if name == crate::redmine_brief::TOOL_NAME && crate::redmine_brief::enabled(desk, pid) {
        return crate::redmine_brief::call(desk, pid, a).await;
    }
    // Статус задачи Redmine и инструменты сборки: из текста — только карточка владельцу (`actions.rs`).
    if crate::redmine_actions::is_tool(name) || crate::ext::TOOLS.contains(&name) {
        if !matches!(caller.role, Role::Curator | Role::Chat) || !crate::redmine_brief::enabled(desk, pid) {
            bail!("Инструмент {name} недоступен этой сессии");
        }
        return match name {
            crate::redmine_actions::TOOL_STATUS => actions::redmine_set_status(desk, pid, a, who(caller)).await,
            _ => crate::ext::redmine_tool(desk, pid, name, a, who(caller)).await,
        };
    }
    if super::code_graph_desk::is_tool(name) && caller.role != Role::Chat {
        return super::code_graph_desk::call(desk, caller, name, a).await;
    }
    if crate::shared_files::is_tool(name) {
        let roots = match &caller.role {
            Role::Chat => crate::shared_files::chat_roots(desk, pid),
            _ => engine::file_roots(desk, &engine::ctx(desk, pid)?),
        };
        return crate::shared_files::call(desk, pid, roots, name, a, caller.role == Role::Curator).await;
    }
    // Секретный файл через форму владельца: куратор, агенты задач и чат проекта.
    if name == crate::secret_files::TOOL {
        return crate::secret_files::request(desk, caller, a).await;
    }
    if caller.role == Role::Chat {
        // План обычного чата (`chat_plan.rs`) — и без своей доски.
        if caller.chat.is_some() {
            if let Some(r) = super::memory::tool_call(desk, caller, name, a).await {
                return r;
            }
        }
        // Доска проекта из обычного чата: только посмотреть и завести задачу.
        if !CHAT_BOARD_TOOLS.contains(&name) {
            bail!("Инструмент {name} недоступен этой сессии");
        }
        if name != "create_task_note" && !super::native(&desk.config(), pid) {
            bail!("{}", super::no_board_reason(&desk.config(), pid));
        }
    } else if let Some(r) = {
        super::schedule::on_tool(desk, caller, name, a);
        super::memory::tool_call(desk, caller, name, a).await
    } {
        return r;
    } else if let Some(r) = super::mcp_pick::tool_call(desk, caller, name, a).await {
        return r;
    } else if let Some(r) = super::rules_review::tool_call(desk, caller, name, a).await {
        return r;
    } else if let Some(r) = super::wake_subs::tool_call(desk, caller, name, a).await {
        return r;
    }
    let resolved = resolve_refs(&desk.board.get(pid), a);
    let a = &resolved;
    match (&caller.role, name) {
        (Role::Curator | Role::Chat, "list_tasks") => list_tasks(desk, pid, a),
        (Role::Curator | Role::Chat, "get_task") => get_task(desk, pid, need(a, "task_id")?, flag(a, "verbose")),
        (Role::Chat, "create_task") => {
            // Из обычного чата проекта (задача Redmine, задача проекта): в Backlog, без
            // запуска — запускают владелец или куратор; куратор узнаёт заметкой.
            let mut n = new_task(a, "chat")?;
            n.peers.clear();
            n.redmine = n.redmine.filter(|_| crate::redmine_brief::enabled(desk, pid));
            let t = engine::create_task(desk, pid, n).await?;
            session::curator_note(desk, pid, &t.id, "заведена из чата проекта (в Backlog)", false).await;
            Ok(json!({ "id": t.id, "number": t.number, "status": "backlog", "repo": t.repo_name, "files": t.attachments }))
        }
        (Role::Curator, "create_task") => {
            let mut n = new_task(a, "curator")?;
            n.redmine = n.redmine.filter(|_| crate::redmine_brief::enabled(desk, pid));
            let t = engine::create_task(desk, pid, n).await?;
            // Пересекается с активной задачей — не запускаем сразу: куратор решает, дописать ли
            // работу в ту задачу (дешевле) или запустить эту отдельно (`start_task`).
            let hint = super::schedule::related_hint(desk, pid, &t);
            let started = match (str_arg(a, "start"), &hint) {
                (Some(_), Some(_)) => None,
                (Some(phase), None) => Some(actions::start(desk, pid, &t.id, phase, None, actions::Who::Curator).await?),
                (None, _) => None,
            };
            let mut out = json!({ "id": t.id, "number": t.number, "status": "backlog", "files": t.attachments, "started": started });
            if let Some(h) = hint {
                let held = if str_arg(a, "start").is_some() { " Not started: call start_task if it really is separate work." } else { "" };
                out["hint"] = json!(format!("{h}{held}"));
            }
            Ok(out)
        }
        // Те же действия, что кнопки доски (`actions.rs`): куратор и чат — с правами не владельца.
        (Role::Curator | Role::Chat, "start_task") => {
            set_effort_arg(desk, pid, a)?;
            actions::start(desk, pid, need(a, "task_id")?, str_arg(a, "phase").unwrap_or("planning"), str_arg(a, "model"), who(caller)).await
        }
        (Role::Curator | Role::Chat, "move_task") => {
            let skip_gate = a.get("skip_gate").and_then(Value::as_bool).unwrap_or(false);
            set_effort_arg(desk, pid, a)?;
            actions::move_task(desk, pid, need(a, "task_id")?, need(a, "action")?, str_arg(a, "model"), skip_gate, who(caller)).await
        }
        (Role::Curator | Role::Chat, "create_task_note") => {
            if !desk.config().project(pid).is_some_and(|p| p.redmine) {
                bail!("Заметки задач Redmine — только у проектов с Redmine");
            }
            let id = redmine_arg(a).ok_or_else(|| anyhow!("Нужен номер задачи Redmine (redmine)"))?;
            let body = crate::app::NoteBody {
                title: str_arg(a, "title").map(String::from),
                projects: Some(list_arg(a, "repos")),
                branch: str_arg(a, "branch").map(String::from),
                add_to_plan: a.get("add_to_plan").and_then(Value::as_bool),
            };
            let note = crate::app::create_redmine_note(desk, id, body).await.map_err(|e| anyhow!("{}", e.message()))?;
            Ok(serde_json::to_value(note)?)
        }
        (Role::Curator | Role::Chat, "open_pr") => actions::open_pr(desk, pid, need(a, "task_id")?, who(caller)).await,
        (Role::Curator, "next_effort") => {
            let raw = need(a, "level")?;
            let level = match crate::models::effort::level(raw) {
                Some(l) => Some(l.to_string()),
                None if matches!(raw.trim(), "" | "board" | "default") => None,
                None => bail!("level: low, medium, high, xhigh или max"),
            };
            let sticky = flag(a, "sticky");
            desk.board.update(pid, |b| {
                b.curator.effort = level.clone();
                b.curator.effort_sticky = sticky && level.is_some();
                b.curator.effort_session = None;
            })?;
            Ok(json!({ "next": level.as_deref().unwrap_or("board"), "sticky": sticky && level.is_some() }))
        }
        (Role::Curator, "send_to_task") => {
            let id = need(a, "task_id")?;
            let text = str_arg(a, "message").or_else(|| str_arg(a, "text")).ok_or_else(|| anyhow!("Нужен параметр message"))?;
            engine::send_to_task(desk, pid, id, text, &list_arg(a, "attachments"), "curator").await
        }
        (Role::Curator, "send_telegram") => {
            let roots = engine::file_roots(desk, &engine::ctx(desk, pid)?);
            let text = str_arg(a, "text").unwrap_or("");
            desk.telegram.curator_send(desk, pid, text, str_arg(a, "path"), &roots, flag(a, "owner_asked")).await
        }
        (Role::Curator, "read_task_output") => engine::read_output(desk, pid, need(a, "task_id")?, limit(a), flag(a, "full")).await,
        (Role::Curator | Role::Chat, "set_priority") => actions::set_priority(desk, pid, need(a, "task_id")?, need(a, "level")?, str_arg(a, "before")),
        (Role::Curator, "set_budget") => {
            let id = need(a, "task_id")?;
            let b = super::budget::parse_args(a).0.ok_or_else(|| anyhow!("budget — сумма в $ больше нуля"))?;
            super::budget::curator_set(desk, pid, id, b, str_arg(a, "why").unwrap_or(""))
        }
        (Role::Curator | Role::Chat, "freeze_task") => {
            actions::freeze(desk, pid, need(a, "task_id")?, a.get("frozen").and_then(Value::as_bool).unwrap_or(true), who(caller)).await
        }
        (Role::Curator, "take_task") => engine::take_task(desk, pid, need(a, "task_id")?, a.get("take").and_then(Value::as_bool).unwrap_or(true)).await,
        (Role::Curator | Role::Chat, "cancel_task") => actions::cancel(desk, pid, need(a, "task_id")?).await,
        (Role::Curator | Role::Chat, "delete_task") => actions::delete(desk, pid, need(a, "task_id")?, who(caller)).await,
        (Role::Curator, "allow_talk") => {
            let ta = need(a, "task_a")?.to_string();
            let tb = need(a, "task_b")?.to_string();
            let mode = str_arg(a, "mode").unwrap_or("message").to_string();
            if mode != "read" && mode != "message" {
                bail!("mode: read или message");
            }
            let revoke = a.get("revoke").and_then(Value::as_bool).unwrap_or(false);
            let b = desk.board.get(pid);
            for t in [&ta, &tb] {
                if t != "*" && b.task(t).is_none() {
                    bail!("Задачи {t} нет на доске");
                }
            }
            desk.board.update(pid, |b| {
                b.grants.retain(|g| !((g.a == ta && g.b == tb) || (g.a == tb && g.b == ta)));
                if !revoke {
                    b.grants.push(Grant { a: ta.clone(), b: tb.clone(), mode: mode.clone() });
                }
            })?;
            Ok(json!({ "ok": true, "grants": desk.board.get(pid).grants }))
        }
        (Role::Curator, "answer_permission") => {
            let task = str_arg(a, "task_id").or_else(|| str_arg(a, "task")).ok_or_else(|| anyhow!("Нужен параметр task_id"))?;
            let task = desk.board.get(pid).resolve(task).map(|t| t.id.clone()).unwrap_or_else(|| task.to_string());
            let answers = a.get("answers").and_then(Value::as_object).map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), String::from))).collect());
            super::permits::answer(desk, pid, &task, need(a, "request_id")?, need(a, "decision")?, str_arg(a, "reason").unwrap_or(""), answers).await
        }
        (Role::Curator, "get_notifications") => {
            let inbox = desk.board.update(pid, |b| std::mem::take(&mut b.curator.inbox))?;
            // Строкой на заметку, длинные — обрезаны (подробности — get_task / read_task_output).
            let lines: Vec<String> = inbox.iter().map(|h| format!("{} {}: {}", h.at, h.kind, store::clip(&h.text, 600))).collect();
            Ok(Value::String(if lines.is_empty() { "Заметок нет.".into() } else { lines.join("\n") }))
        }
        (Role::Task(me), "report") => {
            let text = need(a, "text")?;
            let files = to_curator_files(desk, pid, &list_arg(a, "files"))?;
            let body = crate::uploads::with_attachments_block(text, &files);
            desk.board.log(pid, me, "report", &body);
            let _ = desk.board.update_task(pid, me, |t| t.last_report = Some(store::clip(&body, 4000)));
            session::changed(desk, pid);
            super::qa::on_report(desk, pid, me, &super::brief::lessons_from(text, &list_arg(a, "lessons"))).await;
            // Промежуточный отчёт — информационный: будит подписка «отчёт #N» (`wake.rs`). Отчёт с
            // файлами будит сразу: входящие хранят только текст, картинки до куратора не дошли бы.
            let kind = if files.is_empty() { super::wake::Wake::Report } else { super::wake::Wake::Now };
            session::curator_note_files(desk, pid, me, &format!("отчёт агента: {body}"), kind, &files).await;
            Ok(json!({ "ok": true }))
        }
        (Role::Task(me), "ask_curator") => {
            let text = need(a, "text")?;
            let files = to_curator_files(desk, pid, &list_arg(a, "attachments"))?;
            let body = crate::uploads::with_attachments_block(text, &files);
            let wait = a.get("wait_secs").and_then(Value::as_u64).unwrap_or(0).min(MAX_WAIT);
            desk.board.log(pid, me, "ask", &body);
            let rx = (wait > 0).then(|| {
                let (tx, rx) = tokio::sync::oneshot::channel();
                desk.board.asks.lock().unwrap().insert((pid.to_string(), me.clone()), tx);
                rx
            });
            let how = if wait > 0 { "ответь через send_to_task — агент ждёт ответа в вызове" } else { "ответь через send_to_task" };
            session::curator_note_files(desk, pid, me, &format!("вопрос агента ({how}): {body}"), true, &files).await;
            match rx {
                None => Ok(json!({ "ok": true, "answer": null, "note": "Ответ придёт сообщением в эту сессию между ходами." })),
                Some(rx) => match super::metrics::timed(desk, pid, me, tokio::time::timeout(Duration::from_secs(wait), rx)).await {
                    Ok(Ok((answer, images))) => {
                        let mut v = json!({ "ok": true, "answer": answer });
                        if !images.is_empty() {
                            v[IMAGES_KEY] = serde_json::to_value(images)?;
                        }
                        Ok(v)
                    }
                    _ => {
                        desk.board.asks.lock().unwrap().remove(&(pid.to_string(), me.clone()));
                        Ok(json!({ "ok": true, "answer": null, "note": "Куратор не ответил за отведённое время: ответ придёт сообщением." }))
                    }
                },
            }
        }
        (Role::Task(me), "list_peers") => {
            let b = desk.board.get(pid);
            let peers: Vec<Value> = b.peers(me).into_iter().filter_map(|(id, mode)| b.task(&id).map(|t| json!({ "id": id, "number": t.number, "title": t.title, "status": t.status, "mode": mode }))).collect();
            Ok(json!({ "peers": peers, "note": if peers.is_empty() { "Тебе можно говорить только с куратором (ask_curator, report)." } else { "" } }))
        }
        (Role::Task(me), "message_peer") => {
            let to = need(a, "task_id")?;
            let text = need(a, "text")?;
            if !desk.board.get(pid).may_talk(me, to, "message") {
                bail!("Куратор не разрешал тебе писать задаче {to}. Спроси его (ask_curator).");
            }
            rate_check(desk, pid, me, to)?;
            let r = engine::send_to_task(desk, pid, to, text, &list_arg(a, "files"), &format!("агент задачи {me}")).await?;
            desk.board.log(pid, me, "peer", &format!("→ {to}: {}", store::clip(text, 500)));
            let from = desk.board.task(pid, me).map(|t| t.title).unwrap_or_default();
            let to_title = desk.board.task(pid, to).map(|t| t.title).unwrap_or_default();
            post_curator(desk, pid, &format!("[доска] «{from}» ({me}) → «{to_title}» ({to}): {}", store::clip(text, 300)), false).await;
            Ok(r)
        }
        (Role::Task(me), "read_peer_output") => {
            let to = need(a, "task_id")?;
            if !desk.board.get(pid).may_talk(me, to, "read") {
                bail!("Куратор не разрешал тебе читать задачу {to}.");
            }
            engine::read_output(desk, pid, to, limit(a), flag(a, "full")).await
        }
        (Role::Curator, n) if crate::project_mcp::ops::is_tool(n) => crate::project_mcp::ops::curator_call(desk, pid, n, a).await,
        (Role::Curator, n) if crate::project_skills::is_tool(n) => crate::project_skills::curator_call(desk, pid, n, a).await,
        _ => bail!("Инструмент {name} недоступен этой сессии"),
    }
}

/// `limit` ответов агента в `read_task_output`: по умолчанию 6, не больше 50.
pub(crate) fn limit(a: &Value) -> usize {
    a.get("limit").and_then(Value::as_u64).map(|n| n.clamp(1, 50) as usize).unwrap_or(6)
}
pub(crate) fn flag(a: &Value, k: &str) -> bool {
    a.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn who(caller: &Caller) -> actions::Who {
    match caller.role {
        Role::Chat => actions::Who::Chat,
        _ => actions::Who::Curator,
    }
}

/// Файлы от агента куратору: копия в `uploads/<проект>/board/curator/`.
fn to_curator_files(desk: &Desk, pid: &str, files: &[String]) -> anyhow::Result<Vec<String>> {
    if files.is_empty() {
        return Ok(vec![]);
    }
    let ctx = engine::ctx(desk, pid)?;
    let dest = crate::uploads::uploads_dir(&desk.paths.data_dir, pid).join("board").join("curator");
    engine::copy_files(desk, &ctx, files, &dest)
}

/// Не больше `board.peerRate` сообщений от одного агента другому за 10 минут.
fn rate_check(desk: &Desk, pid: &str, from: &str, to: &str) -> anyhow::Result<()> {
    let mut rate = desk.board.rate.lock().unwrap();
    let q = rate.entry((pid.to_string(), from.to_string(), to.to_string())).or_default();
    let now = Instant::now();
    while q.front().is_some_and(|t| now.duration_since(*t) > PEER_WINDOW) {
        q.pop_front();
    }
    if q.len() >= desk.config().board.peer_rate {
        bail!("Слишком много сообщений задаче {to} за 10 минут ({}). Похоже на пинг-понг: остановись и напиши куратору (report).", q.len());
    }
    q.push_back(now);
    Ok(())
}

pub(crate) fn rpc_result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}
pub(crate) fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Один запрос JSON-RPC; `None` — уведомление (ответа нет).
pub async fn handle(desk: &Arc<Desk>, caller: &Caller, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let version = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
            rpc_result(&id, json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "slvs", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Project board in S.L.V.S.",
            }))
        }
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => {
            let mut tools = match caller.role {
                Role::Curator => curator_tools(),
                Role::Task(_) => task_tools(),
                Role::Chat => chat_tools(desk, &caller.project),
            };
            // Обычный чат со своим планом (`chat_plan.rs`): те же инструменты плана и записей.
            if caller.role == Role::Chat && caller.chat.is_some() && desk.config().board.memory.enabled {
                tools.extend(super::memory::tools());
            }
            if crate::redmine_brief::enabled(desk, &caller.project) {
                tools.push(crate::redmine_brief::tool());
                if matches!(caller.role, Role::Curator | Role::Chat) {
                    tools.extend(crate::redmine_actions::tools());
                }
            }
            if super::code_graph_desk::enabled_for(desk, caller) {
                tools.extend(super::code_graph_desk::tools());
            }
            rpc_result(&id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let mut images = vec![];
            let (text, is_error) = match call(desk, caller, name, &args).await {
                Ok(mut v) => {
                    // Картинки ответа (куратор ответил скриншотом в ask_curator) — блоками image.
                    if let Some(list) = v.as_object_mut().and_then(|o| o.remove(IMAGES_KEY)) {
                        images = serde_json::from_value::<Vec<crate::claude_api::InlineImage>>(list).unwrap_or_default();
                    }
                    // Плотный JSON (отступы pretty — до трети ответа); длинный ответ — в файл с путём.
                    let text = if let Value::String(s) = v { s } else { serde_json::to_string(&v).unwrap_or_default() };
                    (super::mcp_out::spill(desk, &caller.project, name, text), false)
                }
                Err(e) => (format!("{e:#}"), true),
            };
            let mut content = vec![json!({ "type": "text", "text": text })];
            content.extend(images.into_iter().map(|i| json!({ "type": "image", "data": i.data, "mimeType": i.mime })));
            rpc_result(&id, json!({ "content": content, "isError": is_error }))
        }
        _ => rpc_error(&id, -32601, &format!("Method not found: {method}")),
    })
}

/// `POST /mcp/board`.
pub async fn route(State(desk): State<Arc<Desk>>, remote: Option<Extension<crate::app::Remote>>, headers: HeaderMap, body: Bytes) -> Response {
    if remote.is_some_and(|Extension(r)| r.0) {
        return (StatusCode::FORBIDDEN, "MCP доски — только локально").into_response();
    }
    let token = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    let Some(caller) = desk.board.caller(token.trim()) else {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Неизвестный токен доски" }))).into_response();
    };
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(rpc_error(&Value::Null, -32700, "Parse error"))).into_response();
    };
    match msg {
        Value::Array(list) => {
            let mut out = Vec::new();
            for m in &list {
                if let Some(r) = handle(&desk, &caller, m).await {
                    out.push(r);
                }
            }
            if out.is_empty() { StatusCode::ACCEPTED.into_response() } else { Json(Value::Array(out)).into_response() }
        }
        m => match handle(&desk, &caller, &m).await {
            Some(r) => Json(r).into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

/// `GET /mcp/board`: поток сервера не поддерживается.
pub async fn route_get() -> Response {
    StatusCode::METHOD_NOT_ALLOWED.into_response()
}
