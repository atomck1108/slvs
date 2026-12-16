//! Маршруты `/api/telegram…` (ПК и привязанный телефон; токен бота в ответах не отдаётся).

use super::*;

// ---------- маршруты ----------

fn status_response(desk: &AppState) -> Response {
    Json(desk.telegram.status_json()).into_response()
}

async fn route_status(State(desk): State<AppState>) -> Result<Response, ApiError> {
    Ok(status_response(&desk))
}

#[derive(Deserialize)]
struct TokenBody {
    #[serde(default)]
    token: String,
}

async fn route_token(State(desk): State<AppState>, body: Bytes) -> Result<Response, ApiError> {
    let b: TokenBody = serde_json::from_slice(&body).map_err(|_| ApiError::new(400, "Нужно {token}"))?;
    desk.telegram.set_token(&b.token).map_err(|e| ApiError::new(400, e))?;
    if !b.token.trim().is_empty() {
        let _ = desk.telegram.refresh_bot().await.map_err(|e| desk.telegram.warn("проверка токена", &e));
    }
    Ok(status_response(&desk))
}

async fn route_pair(State(desk): State<AppState>) -> Result<Response, ApiError> {
    desk.telegram.start_pairing().ok_or_else(|| ApiError::new(400, "Сначала задайте токен бота"))?;
    Ok(status_response(&desk))
}

async fn route_unpair(State(desk): State<AppState>) -> Result<Response, ApiError> {
    desk.telegram.unpair();
    Ok(status_response(&desk))
}

async fn route_settings(State(desk): State<AppState>, body: Bytes) -> Result<Response, ApiError> {
    let s: Settings = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректные настройки: {e}")))?;
    desk.telegram.set_settings(s);
    Ok(status_response(&desk))
}

async fn route_test(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let v = desk.telegram.test().await.map_err(|e| ApiError::new(502, e))?;
    Ok(Json(v).into_response())
}

/// Пинг вкладки панели: владелец здесь (карточки и сообщения кураторов ждут).
async fn route_presence(State(desk): State<AppState>) -> Result<Response, ApiError> {
    desk.telegram.owner_ping();
    Ok(Json(json!({ "ok": true })).into_response())
}

/// `/api/telegram…`.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/telegram", get(route_status))
        .route("/api/telegram/token", post(route_token))
        .route("/api/telegram/pair", post(route_pair))
        .route("/api/telegram/unpair", post(route_unpair))
        .route("/api/telegram/settings", post(route_settings))
        .route("/api/telegram/test", post(route_test))
        .route("/api/telegram/presence", post(route_presence))
}
