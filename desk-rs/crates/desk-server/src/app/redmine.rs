//! Задачи главного проекта (Redmine): список, задача, заметка, репозитории, план, вложения.

use std::collections::HashMap;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;

use crate::desk::Desk;
use crate::obsidian::NewNote;
use crate::tasks::{get_repos, get_task, get_tasks};
use crate::types::*;

use super::{body_json, is_fresh, ok_json, parse_id, ApiError, ApiResult, AppState};

/// `POST /api/p/:pid/redmine/check` — «Проверить» Redmine проекта.
async fn p_redmine_check(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    match desk.redmine_for(&pid) {
        Some(r) => ok_json(r.check().await),
        None => Err(ApiError::new(404, format!("У проекта «{pid}» Redmine не подключён"))),
    }
}

/// «Проверить» на странице задач Redmine: откуда ключ Redmine (только название) и ответ Redmine.
async fn redmine_check(State(desk): State<AppState>) -> ApiResult {
    ok_json(desk.redmine.check().await)
}

async fn tasks(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let fresh = is_fresh(&q);
    if fresh {
        desk.redmine.reload_settings();
        desk.redmine.clear_cache();
        desk.git.invalidate();
    }
    ok_json(get_tasks(&desk, fresh).await?)
}

async fn task(State(desk): State<AppState>, Path(id): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    ok_json(get_task(&desk, parse_id(&id)?, is_fresh(&q)).await?)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NoteBody {
    pub(crate) title: Option<String>,
    pub(crate) projects: Option<Vec<String>>,
    pub(crate) branch: Option<String>,
    pub(crate) add_to_plan: Option<bool>,
}

async fn task_note(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let id = parse_id(&id)?;
    let body: NoteBody = body_json(&body)?;
    ok_json(create_redmine_note(&desk, id, body).await?)
}

/// Заметка задачи Redmine в Obsidian (task-intake-workflow) и строка в «Плане работ»: кнопка
/// «Создать заметку» и инструмент `create_task_note` куратора и чата — один путь.
pub(crate) async fn create_redmine_note(desk: &Desk, id: i64, body: NoteBody) -> Result<crate::types::TaskNote, ApiError> {
    let issues = desk.redmine.issues_by_ids(&[id], true).await?;
    let Some(issue) = issues.into_iter().next() else {
        return Err(ApiError::new(404, format!("Задача #{id} не найдена в Redmine")));
    };
    // Не загрузилось — так и написать в заметке, а не оставить описание молча пустым.
    let description = match crate::redmine_brief::load_with(&desk.redmine, id).await {
        Ok(d) => d.description,
        Err(e) => format!("_Описание из Redmine не загрузилось: {e}_"),
    };
    let title = body.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from).unwrap_or(issue.subject.clone());
    let note = desk.obsidian.create_task_note(NewNote {
        issue: &issue,
        description,
        title,
        projects: body.projects.unwrap_or_default(),
        branch: body.branch.as_deref().map(str::trim).filter(|b| !b.is_empty()).map(String::from),
        add_to_plan: body.add_to_plan != Some(false),
    })?;
    desk.bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Vault, project: None });
    Ok(note)
}

async fn repos(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    ok_json(get_repos(&desk, is_fresh(&q)).await?)
}

async fn git_fetch(State(desk): State<AppState>) -> ApiResult {
    let results = desk.git.fetch_all().await?;
    desk.bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Git, project: None });
    ok_json(results)
}

async fn plan(State(desk): State<AppState>) -> ApiResult {
    ok_json(desk.obsidian.read_plan()?)
}

async fn redmine_attachment(State(desk): State<AppState>, Path(id): Path<String>) -> ApiResult {
    let res = desk.redmine.fetch_attachment(parse_id(&id)?).await?;
    if !res.status().is_success() {
        return Err(ApiError::new(502, format!("Redmine ответил {}", res.status().as_u16())));
    }
    let h = res.headers();
    let ctype = h.get(header::CONTENT_TYPE).cloned().unwrap_or(HeaderValue::from_static("application/octet-stream"));
    let disp = h.get(header::CONTENT_DISPOSITION).cloned().unwrap_or(HeaderValue::from_static("inline"));
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, ctype)
        .header(header::CONTENT_DISPOSITION, disp)
        // Вложение отдаём как файл, без выполнения скриптов в контексте панели.
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src 'self' data:; style-src 'unsafe-inline'")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from_stream(res.bytes_stream()))
        .unwrap())
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tasks", get(tasks))
        .route("/api/tasks/{id}", get(task))
        .route("/api/tasks/{id}/note", post(task_note))
        .route("/api/repos", get(repos))
        .route("/api/git/fetch", post(git_fetch))
        .route("/api/plan", get(plan))
        .route("/api/redmine/attachments/{id}", get(redmine_attachment))
        .route("/api/redmine/check", post(redmine_check))
        .route("/api/p/{pid}/redmine/check", post(p_redmine_check))
}
