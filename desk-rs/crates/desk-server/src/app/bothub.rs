//! MCP прода проекта (`/api/p/:pid/prod-mcp*`) и учёт расхода BotHub/Cursor.

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::routing::{any, get, post};
use axum::Router;
use serde_json::{json, Value};

use crate::prod_mcp::ProdMcp;
use crate::desk::Desk;

use super::{body_json, ok_json, ApiError, ApiResult, AppState};

/// MCP прода проекта: есть ли он у проекта.
fn prod_mcp_pid(desk: &Desk, pid: String) -> Result<String, ApiError> {
    if desk.prod_mcp.get(&pid).is_none() {
        return Err(ApiError::new(404, format!("У проекта «{pid}» MCP прода не включён (настройки проекта, после перезапуска)")));
    }
    Ok(pid)
}

/// Действие с MCP прода проекта в пуле блокирующих задач; `None` — у проекта его нет.
async fn on_prod_mcp<T: Send + 'static>(desk: &AppState, pid: String, f: impl FnOnce(&ProdMcp) -> T + Send + 'static) -> Result<Option<T>, ApiError> {
    let d = desk.clone();
    Ok(tokio::task::spawn_blocking(move || d.prod_mcp.get(&pid).map(f)).await.map_err(anyhow::Error::from)?)
}

/// MCP прода: что импортировано, что ждёт учётных данных или установки.
async fn prod_mcp_status(desk: AppState, pid: String) -> ApiResult {
    let pid = prod_mcp_pid(&desk, pid)?;
    ok_json(on_prod_mcp(&desk, pid, |m| m.status()).await?)
}

/// «Импортировать из Claude»: найти серверы в настройках Claude заново.
async fn prod_mcp_import(desk: AppState, pid: String) -> ApiResult {
    let pid = prod_mcp_pid(&desk, pid)?;
    ok_json(on_prod_mcp(&desk, pid, |m| m.resync()).await?)
}

/// «Убрать из общего конфига Claude»: только по явному нажатию, с копией ~/.claude.json.
async fn prod_mcp_remove_global(desk: AppState, pid: String) -> ApiResult {
    let pid = prod_mcp_pid(&desk, pid)?;
    match on_prod_mcp(&desk, pid, |m| m.remove_global()).await? {
        Some(Ok(r)) => ok_json(r),
        Some(Err(e)) => Err(ApiError::new(400, format!("{e:#}"))),
        None => Err(ApiError::new(404, "MCP прода не включён")),
    }
}

/// «Проверить серверы» в окне «MCP»: запуск каждого сервера с `initialize` и что CLI сказал при старте сессий
/// проекта.
async fn prod_mcp_probe(desk: AppState, pid: String) -> ApiResult {
    let pid = prod_mcp_pid(&desk, pid)?;
    let Some(st) = on_prod_mcp(&desk, pid.clone(), |m| m.status()).await? else {
        return Err(ApiError::new(404, "MCP прода не включён"));
    };
    let results = match &st.config_file {
        Some(f) => crate::prod_mcp::probe::probe_file(std::path::Path::new(f), Duration::from_secs(25)).await,
        None => vec![],
    };
    let backend = desk.claude();
    let cli: Vec<Value> = backend
        .active_sessions(Some(&pid), crate::claude_api::TaskFilter::Any)
        .into_iter()
        .flat_map(|s| s.mcp.into_iter().map(move |m| json!({ "session": s.title.clone(), "name": m.name, "status": m.status })))
        .collect();
    crate::board::mcp_pick::record(&desk.paths.data_dir, &pid, &results);
    let failed: Vec<&str> = results.iter().filter(|r| !r.ok).map(|r| r.name.as_str()).collect();
    if !failed.is_empty() {
        tracing::warn!("mcp прода {pid}: не отвечают {:?}", failed);
    }
    ok_json(json!({ "results": results, "cli": cli, "status": st }))
}

/// «Импортировать» сервер из общих настроек Cursor/Claude Desktop (`on: false` — убрать).
async fn prod_mcp_extra(desk: AppState, pid: String, body: Value) -> ApiResult {
    let pid = prod_mcp_pid(&desk, pid)?;
    let name = body.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
    if name.is_empty() {
        return Err(ApiError::new(400, "нет name"));
    }
    let on = body.get("on").and_then(Value::as_bool).unwrap_or(true);
    match on_prod_mcp(&desk, pid, move |m| m.set_extra(&name, on)).await? {
        Some(Ok(st)) => ok_json(st),
        Some(Err(e)) => Err(ApiError::new(500, format!("{e:#}"))),
        None => Err(ApiError::new(404, "MCP прода не включён")),
    }
}

pub(crate) async fn p_prod_mcp_status(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    prod_mcp_status(desk, pid).await
}
pub(crate) async fn p_prod_mcp_import(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    prod_mcp_import(desk, pid).await
}
pub(crate) async fn p_prod_mcp_remove_global(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    prod_mcp_remove_global(desk, pid).await
}
pub(crate) async fn p_prod_mcp_probe(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    prod_mcp_probe(desk, pid).await
}
pub(crate) async fn p_prod_mcp_extra(State(desk): State<AppState>, Path(pid): Path<String>, body: Bytes) -> ApiResult {
    prod_mcp_extra(desk, pid, body_json(&body)?).await
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/prod-mcp", get(p_prod_mcp_status))
        .route("/api/p/{pid}/prod-mcp/import", post(p_prod_mcp_import))
        .route("/api/p/{pid}/prod-mcp/remove-global", post(p_prod_mcp_remove_global))
        .route("/api/p/{pid}/prod-mcp/probe", post(p_prod_mcp_probe))
        .route("/api/p/{pid}/prod-mcp/extra", post(p_prod_mcp_extra))
        .route("/api/bothub/usage", get(crate::bothub_usage::usage_route))
        .route("/relay/bothub/v1/{*rest}", any(crate::bothub_usage::relay_route))
        .route("/api/cursor/usage", get(crate::cursor_usage::usage_route))
        .route("/api/usage/session", get(crate::cursor_usage::session_route))
}
