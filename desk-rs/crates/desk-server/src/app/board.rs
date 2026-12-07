//! Своя доска проекта: доска, прогресс, задачи, модели, маршрутизатор.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::Value;

use crate::desk::Desk;
use crate::projects::list_projects;

use super::{body_json, ok_json, ok_true, ApiError, ApiResult, AppState};

/// Своя доска проекта; нет её — понятная причина (что добавить в настройках).
fn require_board(desk: &Desk, pid: &str) -> Result<(), ApiError> {
    if crate::board::native(&desk.config(), pid) {
        Ok(())
    } else {
        Err(ApiError::new(400, crate::board::no_board_reason(&desk.config(), pid)))
    }
}

async fn board(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    require_board(&desk, &pid)?;
    ok_json(crate::board::routes::board(&desk, &pid).await?)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct BoardModelsBody {
    /// `""` — сбросить (по умолчанию «Авто», если маршрутизатор включён), `auto`, `default` или id.
    default_model: Option<String>,
    fallback_model: Option<String>,
}

/// `POST /api/p/:pid/board/models` — настройки доски: модель агентов и модель на время остановки Claude.
async fn board_models(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> ApiResult {
    let b: BoardModelsBody = body_json(&body)?;
    require_board(&desk, &pid)?;
    desk.task_models.set_project(&pid, b.default_model.as_deref(), b.fallback_model.as_deref()).map_err(ApiError::with_status(500))?;
    tokio::spawn(crate::board::engine::sweep(desk.clone(), pid.clone()));
    ok_true()
}

/// `POST /api/p/:pid/board/tasks/:id/route` — спросить маршрутизатор заново (кнопка на карточке).
async fn board_task_route(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> ApiResult {
    require_board(&desk, &pid)?;
    ok_json(crate::board::routes::task_route(&desk, &pid, &id).await?)
}

/// `POST /api/router/choose {project, text}` — «Авто» в чате: модель для первого сообщения.
async fn router_choose(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let v: Value = body_json(&body)?;
    let pid = v.get("project").and_then(Value::as_str).unwrap_or(desk.config().default_project_id()).to_string();
    let text = v.get("text").and_then(Value::as_str).unwrap_or("");
    if !desk.config().router.enabled {
        return Err(ApiError::new(409, "Маршрутизатор выключен (router.enabled: false)"));
    }
    let name = list_projects(&desk.config(), &HashMap::new()).into_iter().find(|p| p.id == pid).map(|p| p.name).unwrap_or_else(|| pid.clone());
    ok_json(crate::model_router::choose_for_chat(&desk, &pid, &name, text).await)
}

/// Прогресс задач доски: `{ tasks: { id: … } }`.
async fn board_progress(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    require_board(&desk, &pid)?;
    ok_json(crate::board::routes::progress(&desk, &pid)?)
}

async fn board_create(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> ApiResult {
    if let Err(e) = require_board(&desk, &pid) {
        tracing::warn!("доска {pid}: задача не заведена — {}", crate::board::no_board_reason(&desk.config(), &pid));
        return Err(e);
    }
    ok_json(crate::board::routes::create(&desk, &pid, body_json(&body)?).await?)
}

async fn board_move(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>, body: Bytes) -> ApiResult {
    let v: Value = body_json(&body)?;
    let action = v.get("action").and_then(Value::as_str).unwrap_or("");
    if !crate::board::MOVE_ACTIONS.contains(&action) {
        let shown = v.get("action").map(|a| a.as_str().map(String::from).unwrap_or_else(|| a.to_string())).unwrap_or_else(|| "undefined".into());
        return Err(ApiError::new(400, format!("Неизвестное действие: {shown}")));
    }
    require_board(&desk, &pid)?;
    ok_json(crate::board::routes::move_task(&desk, &pid, &id, action, v.get("model").and_then(Value::as_str)).await?)
}

async fn board_delete(State(desk): State<AppState>, Path((pid, id)): Path<(String, String)>) -> ApiResult {
    require_board(&desk, &pid)?;
    ok_json(crate::board::routes::delete(&desk, &pid, &id).await?)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board", get(board))
        .route("/api/p/{pid}/board/progress", get(board_progress))
        .route("/api/p/{pid}/board/models", post(board_models))
        .route("/api/p/{pid}/board/tasks", post(board_create))
        .route("/api/p/{pid}/board/tasks/{id}", delete(board_delete))
        .route("/api/p/{pid}/board/tasks/{id}/move", post(board_move))
        .route("/api/p/{pid}/board/tasks/{id}/route", post(board_task_route))
        .route("/api/router/choose", post(router_choose))
}
