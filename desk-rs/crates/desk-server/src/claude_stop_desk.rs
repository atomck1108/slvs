//! Остановка Claude в панели: окружение движка (`claude_stop/`) поверх [`Desk`] и маршруты
//! `/api/claude/stop…`.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

use crate::app::{reopen_session, ApiError, AppState};
use crate::claude_api::{OutgoingMessage, SessionState, SharedBackend};
use crate::claude_stop::{is_claude_subscription, HttpProxy, Pending, Proxy, StopEnv};
use crate::cliproxy::{cliproxy_target, management_key};
use crate::desk::Desk;
use crate::types::{DeskEvent, LimitsInfo, PushMessage};

pub struct DeskStopEnv {
    desk: Weak<Desk>,
}

impl DeskStopEnv {
    pub fn shared(desk: &Arc<Desk>) -> Arc<dyn StopEnv> {
        Arc::new(DeskStopEnv { desk: Arc::downgrade(desk) })
    }
    fn desk(&self) -> anyhow::Result<Arc<Desk>> {
        self.desk.upgrade().ok_or_else(|| anyhow::anyhow!("панель закрывается"))
    }
}

#[async_trait]
impl StopEnv for DeskStopEnv {
    fn backend(&self) -> SharedBackend {
        match self.desk.upgrade() {
            Some(d) => d.claude(),
            None => Arc::new(crate::claude_api::StubBackend),
        }
    }
    fn proxy(&self) -> Option<Arc<dyn Proxy>> {
        let d = self.desk.upgrade()?;
        let key = management_key(&*d.env)?;
        let base_url = cliproxy_target(&*d.env).ok()?.base_url;
        Some(Arc::new(HttpProxy { http: d.http.clone(), base_url, key }))
    }
    async fn limits(&self, fresh: bool) -> LimitsInfo {
        match self.desk() {
            Ok(d) => d.limits.get(d.env.clone(), fresh).await.unwrap_or_else(|e| LimitsInfo { ok: false, error: Some(format!("{e:#}")), observed_at: None, accounts: vec![] }),
            Err(e) => LimitsInfo { ok: false, error: Some(e.to_string()), observed_at: None, accounts: vec![] },
        }
    }
    fn default_model(&self, project_id: &str) -> Option<String> {
        self.desk.upgrade()?.config().default_model(project_id)
    }
    async fn reopen(&self, p: &Pending) -> anyhow::Result<String> {
        let d = self.desk()?;
        let sdk = p.sdk_session_id.clone().ok_or_else(|| anyhow::anyhow!("нет id сессии Claude Code"))?;
        reopen_session(&d, &p.project_id, p.task_key.clone(), &sdk, p.model.clone(), p.permission_mode).await
    }
    fn emit(&self, event: DeskEvent) {
        if let Some(d) = self.desk.upgrade() {
            d.bus.emit(event);
        }
    }
    async fn push(&self, message: PushMessage) {
        if let Some(d) = self.desk.upgrade() {
            d.push.notify(&message, None, true).await;
        }
    }
    async fn failover(&self, s: &SessionState, until: Option<String>) -> bool {
        let Ok(d) = self.desk() else { return false };
        let t = crate::failover::stop_trigger(d.claude_stop.cfg.stop_at, until.as_deref());
        let env = crate::failover_desk::DeskFailoverEnv::shared(&d);
        matches!(d.failover.switch(env, s, t, None).await, crate::failover::Outcome::Switched { .. })
    }
}

// ---------- маршруты ----------

type ApiResult = Result<Response, ApiError>;

/// `GET /api/claude/stop` — состояние остановки, учётки и очередь продолжения.
pub async fn status_route(State(desk): State<AppState>) -> ApiResult {
    let info = desk.limits.get(desk.env.clone(), false).await.ok();
    Ok(Json(desk.claude_stop.status(info.as_ref(), Utc::now()).await).into_response())
}

#[derive(Deserialize)]
struct ActionBody {
    action: String,
}

/// `POST /api/claude/stop/accounts/:id {action: resume|snooze}`.
pub async fn account_route(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let ActionBody { action } = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let env = DeskStopEnv::shared(&desk);
    let info = desk.limits.get(desk.env.clone(), false).await.ok();
    desk.claude_stop.account_action(&*env, &id, &action, info.as_ref(), Utc::now()).await.map_err(|e| ApiError::new(409, format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true })).into_response())
}

/// `POST /api/claude/stop/sessions/:id {action: cancel|continue}` — баннер чата: «Не продолжать» /
/// «Продолжить сейчас» (разовый обход).
pub async fn session_route(State(desk): State<AppState>, Path(id): Path<String>, body: Bytes) -> ApiResult {
    let ActionBody { action } = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    match action.as_str() {
        "cancel" => {
            desk.claude_stop.touched(&id, None).await;
        }
        "continue" => {
            let env = DeskStopEnv::shared(&desk);
            desk.claude_stop.continue_now(&*env, &id, Utc::now()).await.map_err(|e| ApiError::new(409, format!("{e:#}")))?;
        }
        other => return Err(ApiError::new(400, format!("Неизвестное действие: {other}"))),
    }
    desk.bus.emit(DeskEvent::ClaudeStop { notice: None });
    Ok(Json(json!({ "ok": true })).into_response())
}

/// Сообщение в чат при остановленном Claude. `Ok(true)` — ход уже ушёл обходом (`override`);
/// `Ok(false)` — отправлять как обычно (Claude не стоит, модель не Claude или включена `fallbackModel`);
/// 409 — ход не начат, сообщение в очереди до сброса.
pub async fn gate_message(desk: &Arc<Desk>, state: &SessionState, message: &OutgoingMessage, override_stop: bool) -> Result<bool, ApiError> {
    let stop = &desk.claude_stop;
    let sdk = state.sdk_session_id.as_deref();
    let model = state.model.clone().or_else(|| desk.config().default_model(&state.project_id));
    if !is_claude_subscription(model.as_deref()) || stop.stopped_until().await.is_none() {
        // Владелец написал сам — продолжать этот чат автоматически больше не нужно.
        stop.touched(&state.id, sdk).await;
        return Ok(false);
    }
    let now = Utc::now();
    if override_stop {
        let env = DeskStopEnv::shared(desk);
        stop.override_send(&*env, &state.id, message.clone(), now).await.map_err(|e| ApiError::new(409, format!("{e:#}")))?;
        return Ok(true);
    }
    // Цепочка переключения (`models.fallback`): сообщение уходит сразу на следующей доступной модели.
    let until = stop.stopped_until().await.flatten();
    if crate::failover_desk::switch_for_send(desk, state, message, until.as_deref()).await.is_some() {
        stop.touched(&state.id, sdk).await;
        return Ok(true);
    }
    // Запасная модель — только рабочая: у исчерпанного провайдера (BotHub без денег) ход всё равно не пройдёт.
    if let Some(fallback) = stop.cfg.fallback_model.clone().filter(|f| desk.provider_health.for_model(Some(f)).is_none()) {
        desk.claude().set_model(&state.id, Some(fallback)).await?;
        stop.touched(&state.id, sdk).await;
        return Ok(false);
    }
    match stop.gate(state, true, message, now).await {
        Some(blocked) => {
            desk.bus.emit(DeskEvent::ClaudeStop { notice: None });
            Err(ApiError::with(409, json!(blocked)))
        }
        None => Ok(false),
    }
}

/// Запустить фоновую проверку порога.
pub fn spawn(desk: &Arc<Desk>) -> tokio::task::JoinHandle<()> {
    desk.claude_stop.spawn(DeskStopEnv::shared(desk))
}
