//! HTTP-маршруты настроек разрешений.

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::library::guess_risk;
use super::view::err;
use super::{bulk, canonical, forget_chat_rule, project_perms, remove_or_hide, save_custom, save_project, view};
use crate::app::{ApiError, AppState};

/// `POST /api/settings/projects/:pid/permissions/chat-rules/remove {kind, value}` — вид раздела заново.
async fn route_chat_rule_remove(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes)?;
    let value = b["value"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| err(400, "Нужно {kind, value}"))?;
    if !forget_chat_rule(&desk, &pid, b["kind"].as_str().unwrap_or(""), value)? {
        return Err(err(404, format!("Правила «{value}» из чата у проекта нет")));
    }
    Ok(Json(view(&desk, &pid)?).into_response())
}

async fn route_view(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    Ok(Json(view(&desk, &pid)?).into_response())
}

fn body(bytes: &Bytes) -> Result<Value, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| err(400, format!("Некорректный JSON: {e}")))
}

async fn route_save(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    Ok(Json(save_project(&desk, &pid, &body(&bytes)?)?).into_response())
}

async fn route_bulk(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    Ok(Json(bulk(&desk, &pid, &body(&bytes)?)?).into_response())
}

async fn route_custom(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes)?;
    let e = save_custom(&desk.paths.data_dir, &b, "custom").map_err(|e| err(400, e))?;
    let pid = b["projectId"].as_str().unwrap_or_default();
    if b["enable"].as_bool() == Some(true) && !pid.is_empty() {
        let mut allow = project_perms(&desk.paths.data_dir, pid).allow;
        allow.push(e.id.clone());
        save_project(&desk, pid, &json!({ "allow": allow }))?;
    }
    Ok(Json(json!({ "ok": true, "entry": e })).into_response())
}

async fn route_custom_delete(State(desk): State<AppState>, UrlPath(id): UrlPath<String>) -> Result<Response, ApiError> {
    remove_or_hide(&desk.paths.data_dir, &id, None).map_err(|e| err(400, e))?;
    Ok(Json(json!({ "ok": true })).into_response())
}

async fn route_hide(State(desk): State<AppState>, UrlPath(id): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes)?;
    remove_or_hide(&desk.paths.data_dir, &id, Some(b["hidden"].as_bool().unwrap_or(true))).map_err(|e| err(400, e))?;
    Ok(Json(json!({ "ok": true })).into_response())
}

/// Выученное правило проекта — в общую библиотеку (`{ pattern, category?, description?, risk? }`).
async fn route_learned_to_library(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let mut b = body(&bytes)?;
    let pattern = canonical(b["pattern"].as_str().unwrap_or(""));
    if b["risk"].is_null() {
        b["risk"] = json!(guess_risk(&pattern));
    }
    if b["description"].as_str().unwrap_or("").is_empty() {
        b["description"] = json!(format!("выучено куратором в проекте {pid}"));
    }
    let e = save_custom(&desk.paths.data_dir, &b, &format!("куратор ({pid})")).map_err(|e| err(400, e))?;
    // Правило проекта становится записью библиотеки: включённой у этого проекта.
    let mut perms = project_perms(&desk.paths.data_dir, &pid);
    perms.learned.retain(|l| canonical(l) != pattern);
    perms.allow.push(e.id.clone());
    save_project(&desk, &pid, &json!({ "allow": perms.allow, "learned": perms.learned }))?;
    Ok(Json(view(&desk, &pid)?).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/settings/projects/{pid}/permissions", get(route_view).put(route_save))
        .route("/api/settings/projects/{pid}/permissions/bulk", post(route_bulk))
        .route("/api/settings/projects/{pid}/permissions/to-library", post(route_learned_to_library))
        .route("/api/settings/projects/{pid}/permissions/chat-rules/remove", post(route_chat_rule_remove))
        .route("/api/settings/permission-library", post(route_custom))
        .route("/api/settings/permission-library/{id}", axum::routing::delete(route_custom_delete))
        .route("/api/settings/permission-library/{id}/hidden", put(route_hide))
}
