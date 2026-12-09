//! HTTP своей доски: те же маршруты `/api/p/:pid/board…`, что у agtx (их зовут обработчики
//! `app.rs`, когда у проекта своя доска), и новые — куратор, сессия задачи, дифф, PR, знания.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::uploads::{save_board_attachments, IncomingAttachment};
use crate::Desk;

use super::engine::{self, NewTask};
use super::actions::Who;
use super::session;

pub type Res = Result<Value, ApiError>;

fn bad(e: anyhow::Error) -> ApiError {
    let text = format!("{e:#}");
    let status = if text.contains("Политика git") { 409 } else { 400 };
    ApiError::new(status, text)
}

fn need_native(desk: &Desk, pid: &str) -> Result<(), ApiError> {
    if super::native(&desk.config(), pid) { Ok(()) } else { Err(ApiError::new(404, "У проекта нет своей доски (board.engine: native)")) }
}

pub async fn board(desk: &Arc<Desk>, pid: &str) -> Res {
    engine::board_json(desk, pid).await.map_err(bad)
}

pub fn progress(desk: &Desk, pid: &str) -> Res {
    Ok(json!({ "tasks": engine::progress(desk, pid) }))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub title: Option<String>,
    pub description: Option<String>,
    pub referenced_tasks: Option<Vec<String>>,
    pub attachments: Option<Vec<IncomingAttachment>>,
    /// Файлы сверх одного запроса: панель загрузила их заранее (`POST /api/claude/uploads/:pid`).
    pub uploaded: Option<Vec<String>>,
    pub model: Option<String>,
    /// Уровень рассуждения агента (`low`…`max`); пусто — доски.
    pub effort: Option<String>,
    pub repo: Option<String>,
    pub redmine: Option<i64>,
    pub priority: Option<String>,
    pub acceptance: Option<String>,
    /// Бюджет, $, и размер S/M/L (`budget.rs`).
    pub budget: Option<f64>,
    pub size: Option<String>,
    /// Поля задачи сборки владельца ([`crate::ext::TaskExt`]).
    #[serde(flatten)]
    pub ext: crate::ext::TaskExt,
}

pub async fn create(desk: &Arc<Desk>, pid: &str, body: CreateBody) -> Res {
    let attachments = body.attachments.unwrap_or_default();
    let uploaded = body.uploaded.unwrap_or_default();
    if attachments.len() + uploaded.len() > crate::uploads::MAX_MESSAGE_FILES {
        return Err(ApiError::new(400, format!("Не больше {} файлов у задачи", crate::uploads::MAX_MESSAGE_FILES)));
    }
    let mut saved = save_board_attachments(&desk.paths.data_dir, pid, &attachments).map_err(bad)?;
    saved.extend(crate::uploads::load_uploaded(&desk.paths.data_dir, pid, &uploaded).map_err(bad)?.into_iter().map(|a| a.path));
    let n = NewTask {
        title: body.title.unwrap_or_default(),
        description: body.description.unwrap_or_default(),
        saved,
        deps: body.referenced_tasks.unwrap_or_default(),
        repo: body.repo,
        model: body.model,
        effort: body.effort.as_deref().and_then(crate::models::effort::level).map(String::from),
        source: "owner".into(),
        redmine: body.redmine,
        acceptance: body.acceptance.unwrap_or_default(),
        priority: match body.priority.as_deref() {
            Some(p) => super::store::Priority::parse(p).ok_or_else(|| ApiError::new(400, "priority: urgent, high, normal или low"))?,
            None => super::store::Priority::Normal,
        },
        budget: body.budget.filter(|b| b.is_finite() && *b > 0.0),
        size: body.size.as_deref().and_then(super::budget::parse_size),
        ext: body.ext.created_by("owner"),
        ..NewTask::default()
    };
    let t = engine::create_task(desk, pid, n).await.map_err(bad)?;
    Ok(json!({ "id": t.id, "title": t.title, "status": t.status }))
}

/// Кнопки карточки — те же действия, что инструменты куратора и чата (`actions.rs`), от владельца.
pub async fn move_task(desk: &Arc<Desk>, pid: &str, id: &str, action: &str, model: Option<&str>) -> Res {
    super::actions::move_task(desk, pid, id, action, model, false, Who::Owner).await.map_err(bad)
}

pub async fn delete(desk: &Arc<Desk>, pid: &str, id: &str) -> Res {
    super::actions::delete(desk, pid, id, Who::Owner).await.map_err(bad)
}

pub async fn task_route(desk: &Arc<Desk>, pid: &str, id: &str) -> Res {
    let ctx = engine::ctx(desk, pid).map_err(bad)?;
    let b = desk.board.get(pid);
    let t = b.task(id).ok_or_else(|| ApiError::new(404, "Задачи нет на доске"))?;
    let rctx = crate::model_router::gather(desk).await;
    let d = crate::model_router::route_task(desk, &ctx.work, &engine::to_agtx(&b, t), &rctx).await.map_err(|e| ApiError::new(500, format!("{e:#}")))?;
    session::changed(desk, pid);
    Ok(serde_json::to_value(d).unwrap_or_default())
}

type Ar = Result<Response, ApiError>;

fn ok(v: Value) -> Ar {
    Ok(Json(v).into_response())
}

/// `POST /api/p/:pid/board/curator {model?}` — куратор проекта (живой, продолженный или новый).
async fn curator(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let model = v.get("model").and_then(Value::as_str).map(String::from);
    let s = session::ensure_curator_ui(&desk, &pid, model).await.map_err(bad)?;
    ok(serde_json::to_value(s).unwrap_or_default())
}

/// `POST /api/p/:pid/board/tasks/:id/session` — открыть чат задачи (закрытую сессию — продолжить).
/// Задача ищется по id или по номеру («12», «#12»): по номеру на неё ссылается чат.
/// Задача в Done без живой сессии: `{stored}` — её прежний разговор для чтения, без запуска
/// (worktree, прогрев сборки, CLI, «новый разговор» из-за размера); `{continue: true}` — продолжить.
/// Задача в Backlog без разговора: `{draft}` (ничего не запускается); `{start: true}` — поднять агента.
async fn task_session(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let t = desk.board.get(&pid).resolve(&id).cloned().ok_or_else(|| ApiError::new(404, format!("Задачи {id} нет на доске")))?;
    if let Some(s) = session::alive(&desk, t.session_id.as_deref()) {
        return ok(serde_json::to_value(s).unwrap_or_default());
    }
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    if t.status == "done" && !flag(&v, "continue") {
        if let Some(s) = finished_chat(&desk, &pid, &t) {
            return ok(json!({ "stored": s, "task": t.id, "number": t.number }));
        }
    }
    // Задача в Backlog, которая ещё не запускалась: открыть её чат — без фазы, worktree и CLI.
    // Панель показывает пустой чат этой задачи; её агента поднимает первое сообщение (`app.rs`,
    // `create_session`), задача при этом остаётся в Backlog.
    if t.status == "backlog" && t.sdk_session_id.is_none() && !flag(&v, "start") {
        return ok(json!({ "draft": true, "task": t.id, "number": t.number, "title": t.title }));
    }
    let ctx = engine::ctx(&desk, &pid).map_err(bad)?;
    let s = engine::ensure_task_session(&desk, &ctx, &t.id).await.map_err(bad)?;
    ok(serde_json::to_value(s).unwrap_or_default())
}

/// Последний разговор агента задачи из списка чатов: текущий, иначе последняя «Предыдущая часть».
fn finished_chat(desk: &Desk, pid: &str, t: &super::Task) -> Option<crate::claude_api::StoredSession> {
    let parts = desk.board.memory.get(pid, &super::memory::Agent::Task(t.id.clone())).parts;
    t.sdk_session_id.iter().chain(parts.iter().rev()).find_map(|sdk| desk.claude().find_stored_session(sdk))
}

/// Прежний разговор после «Очистить историю»: с `delete` — удалить совсем (как в «Чатах
/// проекта»: запись сразу, файлы через 10 с, «Отменить» в ответе).
async fn drop_old(desk: &Arc<Desk>, old: Option<String>, delete: bool) -> Value {
    let Some(old) = old else { return Value::Null };
    if !delete {
        return json!({ "archived": old });
    }
    match desk.claude().find_stored_session(&old) {
        Some(s) => serde_json::to_value(crate::chats::remove(desk, vec![s], true, vec![]).await).unwrap_or_default(),
        None => json!({ "archived": old, "note": "прежнего разговора нет в списке чатов" }),
    }
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// `POST /api/p/:pid/board/curator/reset {delete?, model?}` — «Очистить историю» куратора.
async fn curator_reset(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let model = v.get("model").and_then(Value::as_str).map(String::from);
    let (s, old) = session::reset_curator(&desk, &pid, model, !flag(&v, "delete")).await.map_err(bad)?;
    let removal = drop_old(&desk, old, flag(&v, "delete")).await;
    session::changed(&desk, &pid);
    ok(json!({ "session": s, "old": removal }))
}

/// `POST /api/p/:pid/board/curator/restart` — перезапустить куратора с тем же разговором.
async fn curator_restart(State(desk): State<AppState>, Path(pid): Path<String>) -> Ar {
    need_native(&desk, &pid)?;
    let s = session::restart_curator(&desk, &pid, "по просьбе владельца").await.map_err(bad)?;
    session::changed(&desk, &pid);
    ok(json!({ "session": s }))
}

/// `POST /api/p/:pid/board/curator/adopt {sdk}` — «Сделать куратором» старый чат проекта.
async fn curator_adopt(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let sdk = v.get("sdk").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| ApiError::new(400, "Нужен sdk — id чата"))?;
    let (s, old) = session::adopt_curator(&desk, &pid, sdk).await.map_err(bad)?;
    session::changed(&desk, &pid);
    ok(json!({ "session": s, "old": old }))
}

/// `POST …/tasks/:id/reset {delete?}` — «Очистить историю» чата задачи (фаза начнётся заново).
async fn task_reset(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let (r, old) = engine::reset_task_chat(&desk, &pid, &id, !flag(&v, "delete")).await.map_err(|e| ApiError::new(409, format!("{e:#}")))?;
    let removal = drop_old(&desk, old, flag(&v, "delete")).await;
    ok(json!({ "result": r, "old": removal }))
}

async fn diff(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> Ar {
    need_native(&desk, &pid)?;
    ok(engine::diff(&desk, &pid, &id).await.map_err(bad)?)
}

async fn pr(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> Ar {
    need_native(&desk, &pid)?;
    ok(super::actions::open_pr(&desk, &pid, &id, Who::Owner).await.map_err(bad)?)
}

async fn cancel(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> Ar {
    need_native(&desk, &pid)?;
    ok(super::actions::cancel(&desk, &pid, &id).await.map_err(bad)?)
}

async fn history(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> Ar {
    need_native(&desk, &pid)?;
    let t = desk.board.task(&pid, &id).map_err(bad)?;
    ok(json!({ "history": t.history, "lastReport": t.last_report, "attachments": t.attachments }))
}

/// `POST …/tasks/:id/priority {level, before?}` — важность и место в очереди.
async fn priority(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let level = v.get("level").and_then(Value::as_str).unwrap_or("normal");
    let before = v.get("before").and_then(Value::as_str).filter(|s| !s.is_empty());
    ok(super::actions::set_priority(&desk, &pid, &id, level, before).map_err(bad)?)
}

/// `POST …/tasks/:id/effort {effort}` — уровень рассуждения агента задачи (`low`…`max`, пусто — доски):
/// со следующего запуска или фазы (сессия с другим уровнем перезапускается с `--resume`).
async fn effort(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    let effort = super::mcp::effort_arg(&v).map_err(bad)?;
    desk.board.update_task(&pid, &id, |t| t.effort = effort.clone()).map_err(bad)?;
    session::changed(&desk, &pid);
    ok(json!({ "effort": effort }))
}

/// `POST …/tasks/:id/freeze {frozen}` — заморозить или разморозить.
async fn freeze(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
    ok(super::actions::freeze(&desk, &pid, &id, v.get("frozen").and_then(Value::as_bool).unwrap_or(true), Who::Owner).await.map_err(bad)?)
}

/// `GET|POST …/board/settings {hiddenColumns?, autoHideEmpty?, mergePhases?}` — колонки доски.
async fn settings(State(desk): State<AppState>, Path(pid): Path<String>) -> Ar {
    need_native(&desk, &pid)?;
    ok(serde_json::to_value(&desk.board.get(&pid).settings).unwrap_or_default())
}

async fn settings_set(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    ok(serde_json::to_value(engine::set_settings(&desk, &pid, &v).map_err(bad)?).unwrap_or_default())
}

/// Знания проекта: инструкции и файлы.
fn knowledge_json(desk: &Desk, pid: &str) -> Value {
    let dir = desk.board.files_dir(pid);
    let mut files: Vec<Value> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| json!({ "name": e.file_name().to_string_lossy(), "path": e.path().to_string_lossy(), "size": e.metadata().map(|m| m.len()).unwrap_or(0) }))
                .collect()
        })
        .unwrap_or_default();
    files.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    json!({ "instructions": desk.board.instructions(pid), "files": files, "dir": dir.to_string_lossy() })
}

async fn knowledge(State(desk): State<AppState>, Path(pid): Path<String>) -> Ar {
    need_native(&desk, &pid)?;
    ok(knowledge_json(&desk, &pid))
}

#[derive(Deserialize, Default)]
struct KnowledgeBody {
    instructions: Option<String>,
    files: Option<Vec<IncomingAttachment>>,
    remove: Option<Vec<String>>,
}

/// `POST /knowledge {instructions?, files?: [{name,mime,data}], remove?: [имя]}`. Инструкции
/// доходят до куратора и агентов при следующем запуске их сессий.
async fn knowledge_set(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let b: KnowledgeBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    if let Some(text) = b.instructions {
        desk.board.set_instructions(&pid, &text).map_err(bad)?;
    }
    let dir = desk.board.files_dir(&pid);
    if let Some(files) = b.files.filter(|f| !f.is_empty()) {
        let saved = save_board_attachments(&desk.paths.data_dir, &pid, &files).map_err(bad)?;
        std::fs::create_dir_all(&dir).map_err(|e| bad(e.into()))?;
        for p in saved {
            let src = std::path::Path::new(&p);
            let name = src.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            std::fs::rename(src, dir.join(&name)).or_else(|_| std::fs::copy(src, dir.join(&name)).map(|_| ())).map_err(|e| bad(e.into()))?;
        }
    }
    for name in b.remove.unwrap_or_default() {
        if name.contains('/') || name.contains("..") {
            return Err(ApiError::new(400, "Некорректное имя файла"));
        }
        let _ = std::fs::remove_file(dir.join(name));
    }
    session::changed(&desk, &pid);
    ok(knowledge_json(&desk, &pid))
}

/// Маршруты только своей доски.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/curator", post(curator))
        .route("/api/p/{pid}/board/curator/reset", post(curator_reset))
        .route("/api/p/{pid}/board/curator/adopt", post(curator_adopt))
        .route("/api/p/{pid}/board/curator/restart", post(curator_restart))
        .route("/api/p/{pid}/board/tasks/{id}/reset", post(task_reset))
        .route("/api/p/{pid}/board/tasks/{id}/session", post(task_session))
        .route("/api/p/{pid}/board/tasks/{id}/diff", get(diff))
        .route("/api/p/{pid}/board/tasks/{id}/pr", post(pr))
        .route("/api/p/{pid}/board/tasks/{id}/cancel", post(cancel))
        .route("/api/p/{pid}/board/tasks/{id}/history", get(history))
        .route("/api/p/{pid}/board/tasks/{id}/priority", post(priority))
        .route("/api/p/{pid}/board/tasks/{id}/freeze", post(freeze))
        .route("/api/p/{pid}/board/tasks/{id}/effort", post(effort))
        .route("/api/p/{pid}/board/settings", get(settings).post(settings_set))
        .route("/api/p/{pid}/board/knowledge", get(knowledge).post(knowledge_set))
        .route("/api/p/{pid}/board/memory", get(memory_get).post(memory_set))
        .route("/api/p/{pid}/board/memory/answer", post(memory_answer))
        .route("/api/p/{pid}/board/curator/pause", post(curator_pause))
        .route("/api/p/{pid}/board/curator/compact", post(curator_compact))
        .route("/api/p/{pid}/board/tasks/{id}/compact", post(task_compact))
        .route("/mcp/board", post(super::mcp::route).get(super::mcp::route_get))
        .merge(super::brief::routes())
        .merge(super::quality::routes())
        .merge(super::schedule::routes())
        .merge(super::qa::routes())
        .merge(super::visual::routes())
        .merge(super::flaky::routes())
        .merge(super::decisions::routes())
        .merge(super::code_graph_desk::routes())
}

// ---------- план, записи, активный режим, контекст ----------

/// План, записи, состояние активного режима и контекст куратора (или агента задачи `?task=`).
pub fn memory_json(desk: &Desk, pid: &str, task: Option<&str>) -> Value {
    let mut v = super::memory::view(desk, pid, task);
    let sid = match task {
        Some(t) => desk.board.task(pid, t).ok().and_then(|t| t.session_id),
        None => desk.board.get(pid).curator.session_id.clone(),
    };
    if let Some(s) = sid.and_then(|id| session::alive(desk, Some(&id))) {
        v["context"] = super::context::usage(desk, &s);
    }
    match task {
        None => {
            v["autopilot"] = super::autopilot::status(desk, pid);
            v["parts"] = json!(desk.board.memory.get(pid, &super::memory::Agent::Curator).parts);
        }
        Some(t) => v["parts"] = json!(desk.board.memory.get(pid, &super::memory::Agent::Task(t.to_string())).parts),
    }
    v
}

/// План обычного чата (`chat_plan.rs`, `?chat=` или `{chat}`): и без своей доски.
fn chat_param(desk: &Desk, pid: &str, chat: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(key) = chat.map(str::trim).filter(|c| !c.is_empty()) else { return Ok(None) };
    if desk.config().project(pid).is_none() {
        return Err(ApiError::new(404, format!("Проекта {pid} нет")));
    }
    Ok(Some(key.to_string()))
}

async fn memory_get(State(desk): State<AppState>, Path(pid): Path<String>, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Ar {
    if let Some(key) = chat_param(&desk, &pid, q.get("chat").map(String::as_str))? {
        return ok(super::memory::view_of(&desk, &pid, &super::memory::Agent::Chat(key)));
    }
    need_native(&desk, &pid)?;
    ok(memory_json(&desk, &pid, q.get("task").map(String::as_str).filter(|t| !t.is_empty())))
}

/// `POST /board/memory {task?, chat?, plan?, state?}` — правка плана и записей владельцем.
async fn memory_set(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    let b: super::memory::MemoryBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    // План обычного чата: и без своей доски.
    if b.task.as_deref().is_none_or(|t| t.trim().is_empty()) && chat_param(&desk, &pid, b.chat.as_deref())?.is_some() {
        return super::memory::edit(&desk, &pid, b).await.map_err(bad).and_then(ok);
    }
    need_native(&desk, &pid)?;
    let task = b.task.clone();
    super::memory::edit(&desk, &pid, b).await.map_err(bad)?;
    ok(memory_json(&desk, &pid, task.as_deref().filter(|t| !t.is_empty())))
}

#[derive(Deserialize)]
struct AnswerBody {
    item: u32,
    text: String,
    /// Обычный чат: ключ плана (`chat_plan.rs`).
    #[serde(default)]
    chat: Option<String>,
}

/// `POST /board/memory/answer {item, text}` — ответ владельца на вопрос куратора по пункту плана.
async fn memory_answer(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    let b: AnswerBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    if let Some(key) = chat_param(&desk, &pid, b.chat.as_deref())? {
        super::chat_plan::answer(&desk, &pid, &key, b.item, &b.text).await.map_err(bad)?;
        return ok(super::memory::view_of(&desk, &pid, &super::memory::Agent::Chat(key)));
    }
    need_native(&desk, &pid)?;
    super::autopilot::answer(&desk, &pid, b.item, &b.text).await.map_err(bad)?;
    ok(memory_json(&desk, &pid, None))
}

#[derive(Deserialize)]
struct PauseBody {
    paused: bool,
}

/// `POST /board/curator/pause {paused}` — «Пауза куратора».
async fn curator_pause(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> Ar {
    need_native(&desk, &pid)?;
    let b: PauseBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    super::autopilot::set_paused(&desk, &pid, b.paused);
    ok(memory_json(&desk, &pid, None))
}

/// `POST /board/curator/compact` — «Сжать сейчас».
async fn curator_compact(State(desk): State<AppState>, Path(pid): Path<String>) -> Ar {
    need_native(&desk, &pid)?;
    let s = session::alive(&desk, desk.board.get(&pid).curator.session_id.as_deref()).ok_or_else(|| ApiError::new(409, "Куратор не запущен"))?;
    if s.status != crate::claude_api::SessionStatus::Idle {
        return Err(ApiError::new(409, "Куратор занят ходом — сожму после него"));
    }
    let sent = super::context::compact(&desk, &s, "владелец нажал «Сжать сейчас»").await;
    let mut v = memory_json(&desk, &pid, None);
    v["sent"] = json!(sent);
    ok(v)
}

/// `POST /board/tasks/:id/compact` — «Сжать сейчас» в чате задачи: только между ходами и без
/// ждущего перехода (итог `/compact` — не фаза).
async fn task_compact(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> Ar {
    need_native(&desk, &pid)?;
    let t = desk.board.task(&pid, &id).map_err(bad)?;
    let s = session::alive(&desk, t.session_id.as_deref()).ok_or_else(|| ApiError::new(409, "Агент задачи не запущен"))?;
    if s.status != crate::claude_api::SessionStatus::Idle || t.pending_phase.is_some() || t.phase_status.as_deref() == Some("working") {
        return Err(ApiError::new(409, "Агент занят фазой — сожму на её границе"));
    }
    let sent = super::context::compact_agent(&desk, &s, "владелец нажал «Сжать сейчас»").await;
    let mut v = memory_json(&desk, &pid, Some(&id));
    v["sent"] = json!(sent);
    ok(v)
}
