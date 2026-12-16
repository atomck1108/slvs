//! HTTP API и фронт — порт `app.ts`: те же пути, JSON и SSE.
//!
//! Здесь — общее: состояние, ошибки API, помощники ответов, сторож запросов и сборка роутера.
//! Маршруты и обработчики — по областям в `app/*.rs`, каждая отдаёт свой `routes()`.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::claude_api::ClaudeError;
use crate::desk::Desk;

mod access;
mod board;
pub(crate) mod bothub;
mod files;
mod frontend;
mod projects;
mod redmine;
mod remote;
mod sessions;
mod status;
mod update;
#[cfg(test)]
mod tests;

pub use access::{allowed_remote_ip, client_ip, cookie_value, guard, is_local_host, CurrentDevice, Remote};
pub(crate) use redmine::{create_redmine_note, NoteBody};
pub use remote::lan_urls;
pub(crate) use sessions::{launch, session_setup};
pub use sessions::reopen_session;

pub type AppState = Arc<Desk>;

// ---------- ошибки ----------

/// Ответ с ошибкой: `{ "error": … }` (как `app.onError` и `c.json({ error }, code)`).
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    pub(crate) body: Value,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> ApiError {
        ApiError { status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), body: json!({ "error": message.into() }) }
    }
    pub(crate) fn with(status: u16, body: Value) -> ApiError {
        ApiError { status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), body }
    }
    /// Для `map_err`: ошибка с кодом `status` и полным текстом причины (`{e:#}`).
    pub(crate) fn with_status<E: std::fmt::Display>(status: u16) -> impl Fn(E) -> ApiError {
        move |e| ApiError::new(status, format!("{e:#}"))
    }
    /// Текст ошибки (поле `error`).
    pub fn message(&self) -> String {
        self.body.get("error").and_then(Value::as_str).map(String::from).unwrap_or_else(|| self.body.to_string())
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> ApiError {
        tracing::error!("{e:#}");
        ApiError::new(500, format!("{e:#}"))
    }
}

impl From<ClaudeError> for ApiError {
    fn from(e: ClaudeError) -> ApiError {
        ApiError::new(e.status(), e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.status.is_server_error() {
            tracing::warn!("API {}: {}", self.status.as_u16(), self.body.get("error").map(|e| e.to_string()).unwrap_or_default());
        }
        (self.status, Json(self.body)).into_response()
    }
}

pub(crate) type ApiResult = Result<Response, ApiError>;

fn ok_json<T: serde::Serialize>(v: T) -> ApiResult {
    Ok(Json(v).into_response())
}

fn ok_true() -> ApiResult {
    ok_json(json!({ "ok": true }))
}

/// Тело запроса как JSON (битый JSON — 500, как `c.req.json()` в Hono).
fn body_json<T: DeserializeOwned>(bytes: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))
}

fn is_fresh(q: &HashMap<String, String>) -> bool {
    matches!(q.get("fresh").map(String::as_str), Some("1" | "true"))
}

fn parse_id(value: &str) -> Result<i64, ApiError> {
    match value.trim().parse::<f64>() {
        Ok(n) if n.fract() == 0.0 && n > 0.0 => Ok(n as i64),
        _ => Err(ApiError::new(400, format!("Некорректный номер задачи: {value}"))),
    }
}

fn deny_json(status: u16, msg: &str) -> Response {
    ApiError::new(status, msg).into_response()
}

/// Сколько запрос может идти, прежде чем о нём напишет журнал.
const SLOW_REQUEST: std::time::Duration = std::time::Duration::from_secs(10);

/// Текст паники для ответа и журнала.
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "паника".into())
}

/// Сторож запросов: паника обработчика — ответ 500 с текстом (а не оборванное соединение, которое
/// WebKit показывает как «Load failed»), долгий запрос — строка в журнале раз в 10 с.
pub async fn watch_request(State(desk): State<AppState>, req: Request, next: Next) -> Response {
    use futures::FutureExt;
    let what = format!("{} {}", req.method(), req.uri().path());
    let started = std::time::Instant::now();
    let run = std::panic::AssertUnwindSafe(next.run(req)).catch_unwind();
    tokio::pin!(run);
    loop {
        tokio::select! {
            r = &mut run => {
                let took = started.elapsed();
                if took > SLOW_REQUEST {
                    tracing::warn!("запрос {what} шёл {} с", took.as_secs());
                }
                return match r {
                    Ok(resp) => resp,
                    Err(p) => {
                        let text = panic_text(&*p);
                        tracing::error!("запрос {what}: паника обработчика: {text}");
                        ApiError::new(500, format!("Внутренняя ошибка сервера ({what}): {text}. Подробности — в журнале desk-server.")).into_response()
                    }
                };
            }
            _ = tokio::time::sleep(SLOW_REQUEST) => {
                tracing::warn!("запрос {what} идёт уже {} с; замки доски: {}", started.elapsed().as_secs(), serde_json::Value::Array(desk.board.held_locks()));
            }
        }
    }
}

/// Все маршруты (без меток входа: их добавляет `server.rs`).
pub fn router(desk: AppState) -> Router {
    Router::new()
        .merge(status::routes())
        .merge(redmine::routes())
        .merge(sessions::routes())
        .merge(files::routes())
        .merge(projects::routes())
        .merge(board::routes())
        .merge(bothub::routes())
        .merge(remote::routes())
        .merge(update::routes())
        .merge(crate::approvals::routes())
        .merge(crate::render_mode::routes())
        .merge(crate::disk::routes())
        .merge(crate::diag::routes())
        .merge(crate::cliproxy_admin::routes())
        .merge(crate::tools_setup::routes())
        .merge(crate::problems::routes())
        .merge(crate::chats::routes())
        .merge(crate::redmine_board::redmine_routes())
        .merge(crate::redmine_actions::routes())
        .merge(crate::ext::routes())
        .merge(crate::board::routes::routes())
        .merge(crate::board::metrics::routes())
        .merge(crate::task_cost::routes())
        .merge(crate::board::mcp_pick::routes())
        .merge(crate::board::warm::routes())
        .merge(crate::project_store::routes())
        .merge(crate::board::permit_library::routes())
        .merge(crate::telegram::routes())
        .merge(crate::board::external::routes())
        .merge(crate::embed::routes())
        .merge(crate::secret_files::routes())
        .fallback(frontend::frontend)
        .layer(axum::middleware::from_fn_with_state(desk.clone(), watch_request))
        .layer(axum::extract::DefaultBodyLimit::max(crate::uploads::MAX_BODY))
        .with_state(desk)
}
