//! Выдача по HTTP.

use super::*;

// ---------- HTTP ----------

fn need_board(desk: &crate::Desk, pid: &str) -> Result<(), ApiError> {
    if super::super::native(&desk.config(), pid) { Ok(()) } else { Err(ApiError::new(404, "У проекта нет своей доски")) }
}

/// `?days=N` запроса; нет или не число — `default`.
fn days_of(q: &HashMap<String, String>, default: i64) -> i64 {
    q.get("days").and_then(|d| d.parse().ok()).unwrap_or(default)
}

/// `GET /api/p/:pid/board/metrics?days=7`.
async fn project_route(State(desk): State<AppState>, AxPath(pid): AxPath<String>, Query(q): Query<HashMap<String, String>>) -> Result<Response, ApiError> {
    need_board(&desk, &pid)?;
    Ok(Json(desk.board.metrics.project_stats(&pid, days_of(&q, 7))).into_response())
}

/// `GET /api/p/:pid/board/tasks/:id/metrics`.
async fn task_route(State(desk): State<AppState>, AxPath((pid, id)): AxPath<(String, String)>) -> Result<Response, ApiError> {
    need_board(&desk, &pid)?;
    Ok(Json(desk.board.metrics.task_stats(&pid, &id)).into_response())
}

/// `GET /api/p/:pid/board/metrics/models?days=30` — то же, что [`Metrics::model_stats`].
async fn models_route(State(desk): State<AppState>, AxPath(pid): AxPath<String>, Query(q): Query<HashMap<String, String>>) -> Result<Response, ApiError> {
    need_board(&desk, &pid)?;
    let since = now_millis() - days_of(&q, 30) * DAY_MS;
    Ok(Json(serde_json::json!({ "models": desk.board.metrics.model_stats(&pid, since) })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/metrics", get(project_route))
        .route("/api/p/{pid}/board/metrics/models", get(models_route))
        .route("/api/p/{pid}/board/tasks/{id}/metrics", get(task_route))
        .merge(super::super::prices::routes())
        .merge(super::super::spend::routes())
        .merge(super::super::budget::routes())
        .merge(super::super::digest::routes())
        .merge(super::super::efficiency::routes())
        .merge(super::super::skill_inject::routes())
        .merge(super::super::conventions::routes())
}
