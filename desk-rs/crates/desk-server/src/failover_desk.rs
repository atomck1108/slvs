//! Переключение моделей в панели: окружение движка (`failover.rs`) поверх [`Desk`] и маршруты
//! `/api/models/fallback`.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::app::{reopen_session, ApiError, AppState};
use crate::claude_api::{OutgoingMessage, SessionState, SharedBackend};
use crate::desk::Desk;
use crate::failover::{FailoverEnv, Outcome, Role, SetChain};
use crate::models::ModelEntry;
use crate::types::{DeskEvent, PushMessage};

pub struct DeskFailoverEnv {
    desk: Weak<Desk>,
}

impl DeskFailoverEnv {
    pub fn shared(desk: &Arc<Desk>) -> Arc<dyn FailoverEnv> {
        Arc::new(DeskFailoverEnv { desk: Arc::downgrade(desk) })
    }
    fn desk(&self) -> anyhow::Result<Arc<Desk>> {
        self.desk.upgrade().ok_or_else(|| anyhow::anyhow!("панель закрывается"))
    }
}

#[async_trait]
impl FailoverEnv for DeskFailoverEnv {
    fn backend(&self) -> SharedBackend {
        match self.desk.upgrade() {
            Some(d) => d.claude(),
            None => Arc::new(crate::claude_api::StubBackend),
        }
    }
    async fn models(&self) -> Vec<ModelEntry> {
        let Ok(d) = self.desk() else { return vec![] };
        let mut models = crate::models::model_list(&d, false).await.map(|i| i.models).unwrap_or_default();
        d.provider_health.annotate(&mut models);
        models
    }
    async fn claude_stopped(&self) -> bool {
        match self.desk() {
            Ok(d) => d.claude_stop.stopped_until().await.is_some(),
            Err(_) => false,
        }
    }
    fn allow_paid(&self) -> bool {
        self.desk.upgrade().is_some_and(|d| d.allow_paid())
    }
    fn default_model(&self, project_id: &str, role: Role) -> Option<String> {
        let d = self.desk.upgrade()?;
        match role {
            Role::Default => d.config().default_model(project_id),
            _ => Some(d.config().board.default_model.clone()),
        }
    }
    async fn restart(&self, s: &SessionState, role: Role, model: Option<String>, fresh: bool) -> anyhow::Result<String> {
        let d = self.desk()?;
        let backend = d.claude();
        match role {
            Role::Curator => {
                if fresh {
                    // Новый разговор; прежний — «предыдущая часть разговора» (старые чаты проекта).
                    let st = crate::board::context::roll_curator(&d, &s.project_id, model, "окно новой модели меньше прежнего разговора").await?;
                    return Ok(st.id);
                }
                // Сначала отвязать сессию от доски: закрытие не должно выглядеть как «куратор упал».
                d.board.update(&s.project_id, |b| b.curator.session_id = None)?;
                backend.close_session(&s.id).await;
                // Чат панели ещё на закрытой сессии: сообщение туда дойдёт до нового куратора.
                crate::board::session::remember_closed(&s.id, &s.project_id);
                let st = crate::board::session::ensure_curator(&d, &s.project_id, model).await?;
                Ok(st.id)
            }
            Role::Task => {
                let task = crate::board::session::task_of_key(s.task_key.as_deref()).ok_or_else(|| anyhow::anyhow!("нет задачи"))?.to_string();
                if fresh {
                    if let Some(prev) = s.sdk_session_id.as_deref() {
                        let agent = crate::board::memory::Agent::Task(task.clone());
                        crate::board::memory::attach_turns(&d, &s.project_id, &agent, prev, &s.cwd).await;
                    }
                    d.board.log(&s.project_id, &task, "session", &format!("новый разговор агента (окно {} меньше прежнего разговора); прежний — {}", model.as_deref().unwrap_or("?"), s.sdk_session_id.as_deref().unwrap_or("?")));
                }
                d.board.update_task(&s.project_id, &task, |t| {
                    t.session_id = None;
                    t.failover_model = model.clone();
                    if fresh {
                        t.sdk_session_id = None;
                        t.sdk_model = None;
                    }
                })?;
                backend.close_session(&s.id).await;
                let ctx = crate::board::engine::ctx(&d, &s.project_id)?;
                let st = crate::board::engine::ensure_task_session(&d, &ctx, &task).await?;
                Ok(st.id)
            }
            Role::Default if fresh => {
                // Новый разговор (прежний слишком большой для провайдера): лента прежнего остаётся
                // перед глазами, разговор CLI — новый; передачу дел кладёт движок в первое сообщение.
                backend.close_session(&s.id).await;
                fresh_chat(&d, s, model).await
            }
            Role::Default => {
                let sdk = s.sdk_session_id.clone().ok_or_else(|| anyhow::anyhow!("нет id сессии Claude Code — перезапустить нельзя"))?;
                backend.close_session(&s.id).await;
                reopen_session(&d, &s.project_id, s.task_key.clone(), &sdk, model, s.permission_mode).await
            }
        }
    }
    async fn task_switched(&self, project_id: &str, task_id: &str, model: Option<&str>, reason: Option<&str>) {
        let Ok(d) = self.desk() else { return };
        // Возврат на свою модель: перезапуск после возвратов (`retry_model`) на другом провайдере
        // больше не нужен — иначе следующий запуск снова увёл бы агента на запасную.
        let own = (model.is_none()).then(|| crate::board::session::own_model(&d, project_id, task_id, false));
        let route = |m: &str| crate::provider_health::route_key(Some(m));
        let _ = d.board.update_task(project_id, task_id, |t| {
            t.failover_model = model.map(String::from);
            t.failover_reason = reason.map(String::from);
            if let Some(m) = model {
                t.launched_model = Some(m.to_string());
            }
            if let (Some(own), Some(r)) = (&own, &t.retry_model) {
                if route(r) != route(own) {
                    t.retry_model = None;
                }
            }
        });
        crate::board::session::changed(&d, project_id);
    }
    async fn task_paused(&self, project_id: &str, task_id: &str, reason: Option<&str>) {
        let Ok(d) = self.desk() else { return };
        let _ = d.board.update_task(project_id, task_id, |t| t.failover_pause = reason.map(String::from));
        crate::board::session::changed(&d, project_id);
    }
    async fn curator_note(&self, project_id: &str, task_id: &str, text: &str) {
        if let Ok(d) = self.desk() {
            crate::board::session::curator_note(&d, project_id, task_id, text, false).await;
        }
    }
    async fn stop_touched(&self, id: &str, sdk: Option<&str>) {
        if let Ok(d) = self.desk() {
            d.claude_stop.touched(id, sdk).await;
        }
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
    async fn checkpoint(&self, s: &SessionState) {
        let Ok(d) = self.desk() else { return };
        if let Some(a) = crate::board::memory::Agent::of(&d, s) {
            crate::board::memory::checkpoint_before(&d, &s.project_id, &a, "перед сменой модели").await;
        }
    }
    fn handoff_tokens(&self) -> u64 {
        self.desk.upgrade().map_or(desk_claude::digest::DEFAULT_TOKENS, |d| d.config().board.context.handoff_tokens)
    }
    async fn handoff(&self, session_id: &str, reason: &str, msg: OutgoingMessage) -> OutgoingMessage {
        let Ok(d) = self.desk() else { return msg };
        let Some(s) = d.claude().session(session_id) else { return msg };
        crate::board::memory::mark_session(&d, &s, reason);
        crate::board::memory::prepare(&d, &s, msg)
    }
    fn model_changed(&self, s: &SessionState, model: Option<&str>, by: &str) {
        if let Some(d) = self.desk.upgrade() {
            d.last_models.record(s.sdk_session_id.as_deref(), &s.project_id, crate::last_model::role_key(s), model, by);
        }
    }
    fn mark(&self, s: &SessionState, reason: &str) {
        if let Some(d) = self.desk.upgrade() {
            crate::board::memory::mark_session(&d, s, reason);
        }
    }
    async fn probe(&self, model: Option<&str>) -> bool {
        let Ok(d) = self.desk() else { return false };
        let Some(model) = model.filter(|m| !m.is_empty()) else { return true };
        let Ok(target) = crate::cliproxy::cliproxy_target(&*d.env) else { return false };
        let ok = probe_model(&d.http, &target.base_url, &target.token, model).await;
        tracing::info!("возврат на {model}: проверочный запрос — {}", if ok { "ответил" } else { "не ответил" });
        ok
    }
    async fn refresh(&self) {
        let Ok(d) = self.desk() else { return };
        let mins = d.failover.cfg.probe_mins;
        // Пробовать стоит, только если кто-то ждёт возврата на свою модель.
        let st = d.failover.snapshot();
        if mins == 0 || (st.switched.is_empty() && st.parked.is_empty()) {
            return;
        }
        if !d.provider_health.expire_errors(mins, chrono::Utc::now()).is_empty() {
            d.bus.emit(DeskEvent::ProviderHealth);
        }
    }
}

/// Новый разговор обычного чата вместо слишком большого: та же задача и режим, лента прежнего
/// разговора показывается выше, `rolledFrom` — прежний разговор (окно чата переходит само).
async fn fresh_chat(d: &Arc<Desk>, s: &SessionState, model: Option<String>) -> anyhow::Result<String> {
    let backend = d.claude();
    let mut setup = crate::app::session_setup(d, &s.project_id).map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    let launch = crate::app::launch(d, &s.project_id).map_err(|e| anyhow::anyhow!("{}", e.message()))?;
    // Новый разговор чата задачи Redmine: задача — снова в системном промпте (раньше терялась).
    crate::board::chat_plan::apply(d, &s.project_id, s.task_key.as_deref(), &mut setup);
    let redmine_note = crate::redmine_brief::apply(d, &s.project_id, s.task_key.as_deref(), &mut setup).await;
    let history = match &s.sdk_session_id {
        Some(sdk) => backend.load_history(sdk, &s.cwd).await.unwrap_or_default(),
        None => vec![],
    };
    let permission_mode = s.permission_mode.and_then(|m| serde_json::to_value(m).ok()).and_then(|v| serde_json::from_value(v).ok());
    let st = backend
        .create_session(crate::claude_api::CreateSession {
            project_id: s.project_id.clone(),
            task_key: s.task_key.clone(),
            coordinator: s.coordinator,
            title: s.title.clone(),
            resume: None,
            permission_mode,
            model,
            history,
            setup,
            launch,
        })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Some(prev) = &s.sdk_session_id {
        backend.set_rolled_from(&st.id, prev);
    }
    crate::redmine_brief::notify(d, &st.id, redmine_note).await;
    Ok(st.id)
}

/// Сообщение в чат при остановленном Claude: переключить сессию по цепочке и отправить сообщение
/// уже на новой модели. `Some(Ok(()))` — ушло; `None` — переключиться не на что (дальше — очередь
/// до сброса, как раньше).
pub async fn switch_for_send(desk: &Arc<Desk>, state: &SessionState, message: &OutgoingMessage, until: Option<&str>) -> Option<()> {
    let t = crate::failover::stop_trigger(desk.claude_stop.cfg.stop_at, until);
    match desk.failover.switch(DeskFailoverEnv::shared(desk), state, t, Some(message.clone())).await {
        Outcome::Switched { sent: true, .. } => Some(()),
        _ => None,
    }
}

type ApiResult = Result<Response, ApiError>;

/// `GET /api/models/fallback?project=<id>` — цепочки по ролям, что доступно, список переключений.
pub async fn view_route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let env = DeskFailoverEnv::shared(&desk);
    Ok(Json(desk.failover.view(&*env, q.get("project").map(String::as_str).filter(|p| !p.is_empty())).await).into_response())
}

/// `POST /api/models/fallback {project?, role, chain: [...] | null}` — задать цепочку роли.
pub async fn set_route(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let b: SetChain = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let role = b.role().ok_or_else(|| ApiError::new(400, format!("Неизвестная роль: {}", b.role)))?;
    desk.failover.set_chain(b.project.as_deref().filter(|p| !p.is_empty()), role, b.chain);
    desk.bus.emit(DeskEvent::ModelFailover { notice: None });
    Ok(Json(json!({ "ok": true })).into_response())
}

/// `POST /api/models/fallback/paid {allowPaid: bool}` — переключатель «Оплата по факту (BotHub)»:
/// пишет `router.allowPaid` в личный слой конфига (`DATA_DIR/desk.config.json`) и действует сразу,
/// без перезапуска панели.
pub async fn paid_route(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let b: serde_json::Value = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let on = b.get("allowPaid").and_then(serde_json::Value::as_bool).ok_or_else(|| ApiError::new(400, "нужно allowPaid: true | false"))?;
    save_allow_paid(&desk.paths.data_dir, on).map_err(|e| ApiError::new(500, format!("не записать настройку: {e:#}")))?;
    desk.set_allow_paid(on);
    tracing::info!("router.allowPaid = {on} (из карточки «Запасные модели»)");
    desk.bus.emit(DeskEvent::ModelFailover { notice: None });
    Ok(Json(json!({ "ok": true, "allowPaid": on })).into_response())
}

/// `router.allowPaid` в личный слой конфига: остальные ключи файла не трогаются.
pub fn save_allow_paid(data_dir: &std::path::Path, on: bool) -> anyhow::Result<()> {
    let file = data_dir.join("desk.config.json");
    let mut root = match std::fs::read_to_string(&file) {
        Ok(t) => serde_json::from_str::<serde_json::Value>(&t).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    let Some(obj) = root.as_object_mut() else { anyhow::bail!("{}: не объект JSON", file.display()) };
    let router = obj.entry("router").or_insert_with(|| json!({}));
    if !router.is_object() {
        *router = json!({});
    }
    router["allowPaid"] = json!(on);
    crate::util::write_json_private(&file, &root)?;
    Ok(())
}

/// Проверочный запрос к модели через CLIProxy (один токен ответа): 2xx — провайдер её обслуживает.
pub async fn probe_model(http: &reqwest::Client, base_url: &str, token: &str, model: &str) -> bool {
    let body = json!({ "model": model, "max_tokens": 1, "messages": [{ "role": "user", "content": "ping" }] });
    let res = http
        .post(format!("{}/v1/messages", base_url.trim_end_matches('/')))
        .header("x-api-key", token)
        .header("authorization", format!("Bearer {token}"))
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await;
    matches!(res, Ok(r) if r.status().is_success())
}
