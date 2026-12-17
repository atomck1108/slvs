use std::sync::Mutex as StdMutex;

use axum::extract::State as AxState;
use axum::routing::{get, patch};
use axum::{Json, Router};
use chrono::TimeZone;

use super::*;
use crate::claude_api::{ClaudeBackend, ClaudeError, ClaudeResult, CreateSession, PermissionAnswer, SessionEvents, StoredSession};
use crate::types::{LimitWindow, NamedLimitWindow, Overage};

fn t(h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 11, h, m, 0).unwrap()
}

fn win(util: Option<f64>, reset: Option<DateTime<Utc>>) -> LimitWindow {
    LimitWindow { utilization: util, status: None, reset_at: reset.map(iso) }
}

fn acc(id: &str, five: f64, week: f64, reset: DateTime<Utc>) -> LimitAccount {
    LimitAccount {
        id: id.into(),
        label: format!("{id}@mail"),
        provider: "claude".into(),
        disabled: false,
        failed: 0,
        cooldowns: vec![],
        status: None,
        representative: None,
        five_hour: win(Some(five), Some(reset)),
        seven_day: win(Some(week), Some(reset + chrono::Duration::days(3))),
        other_windows: vec![],
        overage: Overage { status: None, reason: None },
        observed_at: Some(iso(t(10, 0))),
        recent: vec![],
        stale: false,
    }
}

fn info(accounts: Vec<LimitAccount>) -> LimitsInfo {
    LimitsInfo { ok: true, error: None, observed_at: None, accounts }
}

// ---------- порог ----------

#[test]
fn threshold_per_window() {
    let now = t(10, 0);
    let a = acc("a", 0.95, 0.5, t(12, 0));
    let h = hits(&a, 95, now, None);
    assert_eq!(h.len(), 1);
    assert_eq!((h[0].window.as_str(), h[0].label.as_str()), ("5h", "5 ч"));
    assert!(hits(&acc("a", 0.949, 0.5, t(12, 0)), 95, now, None).is_empty());
    // Недельное окно Opus.
    let mut b = acc("b", 0.1, 0.2, t(12, 0));
    b.other_windows.push(NamedLimitWindow { key: "7d_opus".into(), utilization: Some(0.97), status: None, reset_at: Some(iso(t(20, 0))) });
    let h = hits(&b, 95, now, None);
    assert_eq!(h[0].label, "неделя Opus");
    assert_eq!(resume_at(&h, now), t(20, 0));
    // Сброс окна прошёл — старые цифры не считаются.
    assert!(hits(&acc("a", 0.99, 0.5, t(9, 0)), 95, now, None).is_empty());
    // Оба окна: продолжение после самого позднего сброса.
    let both = hits(&acc("a", 0.99, 0.96, t(12, 0)), 95, now, None);
    assert_eq!(both.len(), 2);
    assert_eq!(resume_at(&both, now), t(12, 0) + chrono::Duration::days(3));
    // «rejected» без процента — 100 %.
    let mut r = acc("r", 0.0, 0.0, t(12, 0));
    r.five_hour = LimitWindow { utilization: None, status: Some("rejected".into()), reset_at: Some(iso(t(12, 0))) };
    assert_eq!(hits(&r, 95, now, None)[0].percent, 100.0);
}

#[test]
fn config_and_models() {
    let d = StopConfig::from_config(&Value::Null);
    assert_eq!((d.enabled, d.stop_at, d.resume_gap_secs), (true, 95, 25));
    let c = StopConfig::from_config(&json!({"stopAt": 90, "fallbackModel": "gpt-5", "continueText": "дальше"}));
    assert_eq!((c.stop_at, c.fallback_model.as_deref(), c.continue_text.as_str()), (90, Some("gpt-5"), "дальше"));
    assert!(!StopConfig::from_config(&json!({"stopAt": 0})).enabled);
    assert!(is_claude_subscription(None));
    assert!(is_claude_subscription(Some("claude-opus-4-5")));
    assert!(is_claude_subscription(Some("sonnet")));
    assert!(!is_claude_subscription(Some("gpt-5")));
    assert!(!is_claude_subscription(Some("bothub/claude-sonnet-4")));
    assert!(!is_claude_subscription(Some("cursor/claude-4.5-sonnet")));
    // Id, которым отвечает BotHub на bothub/claude-…, — тоже не подписка.
    assert!(!is_claude_subscription(Some("anthropic/claude-opus-5.5")));
    assert!(is_claude_subscription(Some("claude-fable-5-2")));
    assert_eq!(chats_word(1), "чат");
    assert_eq!(chats_word(3), "чата");
    assert_eq!(chats_word(11), "чатов");
}

// ---------- поддельный CLIProxy ----------

#[derive(Default)]
struct FakeProxyState {
    files: StdMutex<Vec<Value>>,
    calls: StdMutex<Vec<(String, bool)>>,
}

async fn fake_cliproxy() -> (String, Arc<FakeProxyState>) {
    let st = Arc::new(FakeProxyState::default());
    async fn list(AxState(st): AxState<Arc<FakeProxyState>>) -> Json<Value> {
        Json(json!({ "files": st.files.lock().unwrap().clone() }))
    }
    async fn status(AxState(st): AxState<Arc<FakeProxyState>>, headers: axum::http::HeaderMap, Json(body): Json<Value>) -> (axum::http::StatusCode, Json<Value>) {
        if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("Bearer mgmt") {
            return (axum::http::StatusCode::UNAUTHORIZED, Json(json!({"error": "bad key"})));
        }
        let name = body["name"].as_str().unwrap_or_default().to_string();
        let disabled = body["disabled"].as_bool().unwrap();
        let mut files = st.files.lock().unwrap();
        let Some(f) = files.iter_mut().find(|f| f["id"] == name.as_str()) else {
            return (axum::http::StatusCode::NOT_FOUND, Json(json!({"error": "auth file not found"})));
        };
        f["disabled"] = json!(disabled);
        st.calls.lock().unwrap().push((name, disabled));
        (axum::http::StatusCode::OK, Json(json!({"status": "ok", "disabled": disabled})))
    }
    let app = Router::new()
        .route("/v0/management/auth-files", get(list))
        .route("/v0/management/auth-files/status", patch(status))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), st)
}

/// Учётка в формате `/v0/management/auth-files`.
fn raw_file(id: &str, five: f64, reset: DateTime<Utc>, disabled: bool) -> Value {
    json!({
        "id": id, "name": id, "provider": "claude", "email": format!("{id}@mail"), "disabled": disabled,
        "quota": {"observed_at": iso(t(10, 0)), "signals": {
            "Anthropic-Ratelimit-Unified-5h-Utilization": five.to_string(),
            "Anthropic-Ratelimit-Unified-5h-Reset": reset.timestamp().to_string(),
            "Anthropic-Ratelimit-Unified-7d-Utilization": "0.3",
            "Anthropic-Ratelimit-Unified-7d-Reset": (reset + chrono::Duration::days(3)).timestamp().to_string(),
        }}
    })
}

fn parse_files(st: &FakeProxyState) -> LimitsInfo {
    let files: Vec<crate::limits::RawFile> = serde_json::from_value(Value::Array(st.files.lock().unwrap().clone())).unwrap();
    info(files.into_iter().map(crate::limits::account).collect())
}

// ---------- поддельная панель ----------

#[derive(Default)]
struct FakeBackend {
    sessions: StdMutex<Vec<SessionState>>,
    sent: StdMutex<Vec<(String, String)>>,
    interrupts: StdMutex<Vec<String>>,
    created: StdMutex<Vec<CreateSession>>,
}

fn session(id: &str, sdk: &str, model: &str, status: SessionStatus) -> SessionState {
    SessionState {
        id: id.into(),
        sdk_session_id: Some(sdk.into()),
        project_id: "gearsmiths".into(),
        task_key: None,
        coordinator: false,
        title: format!("чат {id}"),
        status,
        permission_mode: Some(PermissionMode::Auto),
        model: Some(model.into()),
        cwd: "/repo".into(),
        cost_usd: 0.0,
        created_at: "t".into(),
        mcp: vec![],
        error: None,
        turn: None,
        images_rejected_by: None,
        reported_model: None,
        exhausted: None,
        loop_alert: None,
        context_tokens: None,
        compactions: 0,
        launch_model: None,
        rolled_from: None,
    }
}

impl FakeBackend {
    fn set_status(&self, id: &str, status: SessionStatus) {
        for s in self.sessions.lock().unwrap().iter_mut().filter(|s| s.id == id) {
            s.status = status;
        }
    }
}

#[async_trait]
impl ClaudeBackend for FakeBackend {
    async fn create_session(&self, r: CreateSession) -> ClaudeResult<SessionState> {
        let id = format!("new-{}", self.created.lock().unwrap().len());
        let s = session(&id, r.resume.as_deref().unwrap_or("x"), r.model.as_deref().unwrap_or("claude"), SessionStatus::Idle);
        self.created.lock().unwrap().push(r);
        self.sessions.lock().unwrap().push(s.clone());
        Ok(s)
    }
    fn session(&self, id: &str) -> Option<SessionState> {
        self.sessions.lock().unwrap().iter().find(|s| s.id == id).cloned()
    }
    fn subscribe(&self, id: &str) -> ClaudeResult<SessionEvents> {
        let s = self.session(id).ok_or(ClaudeError::SessionNotFound)?;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let items = vec![ChatItem::Tool { id: "tool1".into(), ts: "t".into(), name: "Bash".into(), input: json!({}), status: ToolStatus::Running, result: None, parent_id: None, end_ts: None, subagent: None }];
        let snapshot: SessionEvent = serde_json::from_value(json!({"type": "snapshot", "state": s, "items": items})).unwrap();
        tx.send(snapshot).unwrap();
        // Инструмент доделывается — граница хода.
        tx.send(SessionEvent::Item { item: ChatItem::Tool { id: "tool1".into(), ts: "t".into(), name: "Bash".into(), input: json!({}), status: ToolStatus::Ok, result: Some("ok".into()), parent_id: None, end_ts: None, subagent: None } })
            .unwrap();
        std::mem::forget(tx);
        Ok(rx)
    }
    async fn send(&self, id: &str, m: OutgoingMessage) -> ClaudeResult<()> {
        self.sent.lock().unwrap().push((id.into(), m.prompt));
        Ok(())
    }
    async fn answer(&self, _: &str, _: &str, _: PermissionAnswer) -> ClaudeResult<()> {
        Ok(())
    }
    async fn interrupt(&self, id: &str) -> ClaudeResult<()> {
        self.interrupts.lock().unwrap().push(id.into());
        self.set_status(id, SessionStatus::Idle);
        Ok(())
    }
    async fn set_mode(&self, _: &str, _: PermissionMode) -> ClaudeResult<()> {
        Ok(())
    }
    async fn close_session(&self, id: &str) {
        self.set_status(id, SessionStatus::Closed);
    }
    async fn close_all(&self) {}
    fn active_sessions(&self, _: Option<&str>, _: TaskFilter<'_>) -> Vec<SessionState> {
        self.sessions.lock().unwrap().clone()
    }
    async fn load_history(&self, _: &str, _: &str) -> ClaudeResult<Vec<ChatItem>> {
        Ok(vec![])
    }
    fn stored_sessions(&self, _: &str, _: Option<&str>) -> Vec<StoredSession> {
        vec![]
    }
    fn find_stored_session(&self, _: &str) -> Option<StoredSession> {
        None
    }
    fn stored_session_count(&self, _: &str, _: &str) -> usize {
        0
    }
}

struct FakeEnv {
    backend: Arc<FakeBackend>,
    proxy_url: String,
    cliproxy: Arc<FakeProxyState>,
    pushes: StdMutex<Vec<String>>,
    /// Переключение моделей (`failover.rs`) берёт прерванный чат: в очередь продолжения он не встаёт.
    failover_ok: std::sync::atomic::AtomicBool,
    failovers: StdMutex<Vec<String>>,
}

#[async_trait]
impl StopEnv for FakeEnv {
    fn backend(&self) -> SharedBackend {
        self.backend.clone()
    }
    fn proxy(&self) -> Option<Arc<dyn Proxy>> {
        Some(Arc::new(HttpProxy { http: reqwest::Client::new(), base_url: self.proxy_url.clone(), key: "mgmt".into() }))
    }
    async fn limits(&self, _fresh: bool) -> LimitsInfo {
        parse_files(&self.cliproxy)
    }
    fn default_model(&self, _: &str) -> Option<String> {
        None
    }
    async fn reopen(&self, p: &Pending) -> anyhow::Result<String> {
        let s = self
            .backend
            .create_session(CreateSession {
                project_id: p.project_id.clone(),
                task_key: p.task_key.clone(),
                coordinator: false,
                title: p.title.clone(),
                resume: p.sdk_session_id.clone(),
                permission_mode: p.permission_mode,
                model: p.model.clone(),
                history: vec![],
                setup: serde_json::from_value(json!({"cwd": p.cwd, "additionalDirectories": [], "append": "", "allowedTools": [], "disallowedTools": []})).unwrap(),
                launch: serde_json::from_value(json!({"baseUrl": "", "authToken": "", "executable": null, "defaultModel": null})).unwrap(),
            })
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(s.id)
    }
    fn emit(&self, _: DeskEvent) {}
    async fn push(&self, m: PushMessage) {
        self.pushes.lock().unwrap().push(m.title);
    }
    async fn failover(&self, s: &SessionState, _until: Option<String>) -> bool {
        self.failovers.lock().unwrap().push(s.id.clone());
        self.failover_ok.load(std::sync::atomic::Ordering::SeqCst)
    }
}

async fn setup(files: Vec<Value>) -> (Arc<FakeEnv>, tempfile::TempDir) {
    let (url, cliproxy) = fake_cliproxy().await;
    *cliproxy.files.lock().unwrap() = files;
    let env = Arc::new(FakeEnv {
        backend: Arc::new(FakeBackend::default()),
        proxy_url: url,
        cliproxy,
        pushes: StdMutex::default(),
        failover_ok: Default::default(),
        failovers: StdMutex::default(),
    });
    (env, tempfile::tempdir().unwrap())
}

fn cfg() -> StopConfig {
    StopConfig { resume_gap_secs: 0, ..StopConfig::default() }
}

// ---------- CLIProxy: выключить, включить, не трогать чужое ----------

#[tokio::test]
async fn disables_at_threshold_and_reenables_after_reset() {
    let reset = t(12, 0);
    let (env, dir) = setup(vec![raw_file("a.json", 0.96, reset, false), raw_file("b.json", 0.5, reset, false), raw_file("own.json", 0.99, reset, true)]).await;
    let stop = ClaudeStop::load(cfg(), dir.path());
    // Одна из двух рабочих учёток на пороге: выключена только она, Claude в целом работает.
    let (was, is) = stop.check(&*env, &env.limits(true).await, t(10, 0)).await;
    assert_eq!((was, is), (false, false));
    assert_eq!(*env.cliproxy.calls.lock().unwrap(), vec![("a.json".to_string(), true)]);
    // Учётку, выключенную владельцем, не трогаем ни сейчас, ни после сброса.
    let st = stop.snapshot().await;
    assert!(st.accounts.contains_key("a.json") && !st.accounts.contains_key("own.json"));
    assert_eq!(st.accounts["a.json"].resume_at, iso(reset));

    // Вторая дошла до порога — остановлено всё.
    env.cliproxy.files.lock().unwrap()[1] = raw_file("b.json", 0.97, t(11, 0), false);
    let (_, is) = stop.check(&*env, &env.limits(true).await, t(10, 5)).await;
    assert!(is);
    assert_eq!(stop.stopped_until().await, Some(Some(iso(t(11, 0)))));

    // Перезапуск панели: состояние из файла.
    let stop = ClaudeStop::load(cfg(), dir.path());
    assert!(stop.snapshot().await.stopped_since.is_some());

    // Сброс окна b: включаем (старые 97 % не считаются — сброс прошёл), Claude снова работает.
    let (was, is) = stop.check(&*env, &env.limits(true).await, t(11, 1)).await;
    assert_eq!((was, is), (true, false));
    assert_eq!(env.cliproxy.calls.lock().unwrap().last(), Some(&("b.json".to_string(), false)));
    // a ещё ждёт своего сброса.
    assert!(stop.snapshot().await.accounts.contains_key("a.json"));
    stop.check(&*env, &env.limits(true).await, t(12, 1)).await;
    assert!(stop.snapshot().await.accounts.is_empty());
    let calls = env.cliproxy.calls.lock().unwrap().clone();
    assert!(!calls.iter().any(|(id, _)| id == "own.json"));
    assert_eq!(calls.len(), 4);
}

#[tokio::test]
async fn owner_reenabled_account_is_left_alone_until_reset() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.96, t(12, 0), false)]).await;
    let stop = ClaudeStop::load(cfg(), dir.path());
    stop.check(&*env, &env.limits(true).await, t(10, 0)).await;
    // Владелец включил учётку в CLIProxy сам.
    env.cliproxy.files.lock().unwrap()[0]["disabled"] = json!(false);
    let (_, is) = stop.check(&*env, &env.limits(true).await, t(10, 1)).await;
    assert!(!is);
    let st = stop.snapshot().await;
    assert!(st.accounts.is_empty());
    assert_eq!(st.snoozes["a.json"].kind, SnoozeKind::OwnerEnabled);
    stop.check(&*env, &env.limits(true).await, t(10, 2)).await;
    assert_eq!(env.cliproxy.calls.lock().unwrap().len(), 1, "повторно не выключаем");
}

#[tokio::test]
async fn account_buttons_resume_and_snooze() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.96, t(12, 0), false)]).await;
    let stop = ClaudeStop::load(cfg(), dir.path());
    stop.check(&*env, &env.limits(true).await, t(10, 0)).await;
    stop.account_action(&*env, "a.json", "snooze", None, t(10, 1)).await.unwrap();
    assert_eq!(env.cliproxy.calls.lock().unwrap().last(), Some(&("a.json".to_string(), false)));
    stop.check(&*env, &env.limits(true).await, t(10, 2)).await;
    assert!(stop.snapshot().await.accounts.is_empty(), "до сброса не останавливаем");
    assert!(stop.account_action(&*env, "a.json", "resume", None, t(10, 3)).await.is_err());
}

#[tokio::test]
async fn gate_only_when_cliproxy_refuses() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.99, t(12, 0), false)]).await;
    // Ключ не тот — CLIProxy не даёт выключить: стоят только чаты панели, причина видна.
    let bad = FakeEnvBadKey(env.clone());
    let stop = ClaudeStop::load(cfg(), dir.path());
    let (_, is) = stop.check(&bad, &env.limits(true).await, t(10, 0)).await;
    assert!(is);
    let st = stop.snapshot().await;
    assert!(!st.accounts["a.json"].in_proxy);
    assert!(st.accounts["a.json"].proxy_error.as_deref().unwrap().contains("401"));
}

struct FakeEnvBadKey(Arc<FakeEnv>);

#[async_trait]
impl StopEnv for FakeEnvBadKey {
    fn backend(&self) -> SharedBackend {
        self.0.backend()
    }
    fn proxy(&self) -> Option<Arc<dyn Proxy>> {
        Some(Arc::new(HttpProxy { http: reqwest::Client::new(), base_url: self.0.proxy_url.clone(), key: "wrong".into() }))
    }
    async fn limits(&self, f: bool) -> LimitsInfo {
        self.0.limits(f).await
    }
    fn default_model(&self, _: &str) -> Option<String> {
        None
    }
    async fn reopen(&self, p: &Pending) -> anyhow::Result<String> {
        self.0.reopen(p).await
    }
    fn emit(&self, _: DeskEvent) {}
    async fn push(&self, _: PushMessage) {}
}

// ---------- чаты: прерывание, очередь, продолжение ----------

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("не дождались: {what}");
}

#[tokio::test]
async fn switched_chat_is_not_resumed_twice() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.97, t(12, 0), false)]).await;
    env.failover_ok.store(true, std::sync::atomic::Ordering::SeqCst);
    env.backend.sessions.lock().unwrap().push(session("run", "sdk-run", "opus", SessionStatus::Running));
    let stop = ClaudeStop::load(cfg(), dir.path());
    let dyn_env: Arc<dyn StopEnv> = env.clone();
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(10, 0)).await;
    wait_for("переключение", || env.failovers.lock().unwrap().clone() == vec!["run".to_string()]).await;
    // Чат продолжился на другой модели — после сброса его не продолжать ещё раз.
    wait_for("очередь пуста", || queue_empty_on_disk(&stop)).await;
}

fn queue_empty_on_disk(stop: &ClaudeStop) -> bool {
    std::fs::read_to_string(&stop.path).ok().and_then(|t| serde_json::from_str::<StopState>(&t).ok()).is_some_and(|s| s.queue.is_empty() && s.stopped_since.is_some())
}

#[tokio::test]
async fn stop_interrupts_queues_and_resumes_in_order() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.97, t(12, 0), false)]).await;
    {
        let mut s = env.backend.sessions.lock().unwrap();
        s.push(session("run", "sdk-run", "claude-opus-4-5", SessionStatus::Running));
        s.push(session("gpt", "sdk-gpt", "gpt-5", SessionStatus::Running));
        // Claude через BotHub и Cursor — не подписка: остановка их не прерывает и не держит.
        s.push(session("bh", "sdk-bh", "bothub/claude-opus-5.5", SessionStatus::Running));
        s.push(session("cur", "sdk-cur", "cursor/claude-4.5-sonnet", SessionStatus::Running));
        s.push(session("idle", "sdk-idle", "claude-sonnet-4-5", SessionStatus::Idle));
        s.push(session("touched", "sdk-touched", "sonnet", SessionStatus::Idle));
        s.push(session("closed", "sdk-closed", "sonnet", SessionStatus::Closed));
    }
    let stop = ClaudeStop::load(cfg(), dir.path());
    let dyn_env: Arc<dyn StopEnv> = env.clone();
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(10, 0)).await;
    // Ход Claude прерван на границе инструмента; ход GPT не тронут.
    wait_for("прерывание", || env.backend.interrupts.lock().unwrap().clone() == vec!["run".to_string()]).await;
    assert!(env.pushes.lock().unwrap()[0].starts_with("Лимит Claude 95 % — остановлено до"));

    // Сообщения во время остановки: в очередь, по порядку.
    let msg = |p: &str| OutgoingMessage { display_text: p.into(), with_context: false, prompt: p.into(), images: vec![], attachments: vec![] };
    let idle = env.backend.session("idle").unwrap();
    let b = stop.gate(&idle, true, &msg("сделай тесты"), t(10, 1)).await.unwrap();
    assert!(b.queued && b.claude_stop && b.error.contains("Лимит Claude 95 %"));
    assert!(stop.gate(&env.backend.session("gpt").unwrap(), false, &msg("x"), t(10, 1)).await.is_none(), "не Claude — не держим");
    let bh = env.backend.session("bh").unwrap();
    assert!(!is_claude_subscription(bh.model.as_deref()));
    assert!(stop.gate(&bh, is_claude_subscription(bh.model.as_deref()), &msg("продолжи"), t(10, 1)).await.is_none(), "BotHub-Claude — не подписка, не держим");
    stop.gate(&env.backend.session("touched").unwrap(), true, &msg("забудь"), t(10, 2)).await.unwrap();
    stop.gate(&env.backend.session("closed").unwrap(), true, &msg("закрытый"), t(10, 3)).await.unwrap();
    // Владелец сам что-то сделал с чатом — его не продолжаем.
    assert!(stop.touched("touched", None).await);
    // Перезапуск: очередь из файла.
    let stop = ClaudeStop::load(cfg(), dir.path());
    let kinds: Vec<_> = stop.snapshot().await.queue.iter().map(|p| (p.session_id.clone(), p.kind)).collect();
    assert_eq!(
        kinds,
        vec![("run".into(), PendingKind::Interrupted), ("idle".into(), PendingKind::Blocked), ("closed".into(), PendingKind::Blocked)]
    );

    // Сброс: включаем учётку, продолжаем по порядку; закрытый чат поднимается через --resume.
    env.cliproxy.files.lock().unwrap()[0] = raw_file("a.json", 0.2, t(17, 0), true);
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(12, 1)).await;
    wait_for("продолжение", || env.backend.sent.lock().unwrap().len() == 3).await;
    let sent = env.backend.sent.lock().unwrap().clone();
    assert_eq!(sent[0], ("run".to_string(), format!("[S.L.V.S.] {DEFAULT_CONTINUE}")));
    assert_eq!(sent[1], ("idle".to_string(), "сделай тесты".to_string()));
    assert_eq!(sent[2], ("new-0".to_string(), "закрытый".to_string()));
    {
        let created = env.backend.created.lock().unwrap();
        assert_eq!(created[0].resume.as_deref(), Some("sdk-closed"));
        assert_eq!(created[0].model.as_deref(), Some("sonnet"));
        assert_eq!(created[0].permission_mode, Some(PermissionMode::Auto));
    }
    assert!(env.pushes.lock().unwrap().iter().any(|p| p == "Лимит Claude сброшен — продолжаю 3 чата"));
    wait_for("очередь пуста", || !stop.is_resuming()).await;
    assert!(stop.snapshot().await.queue.is_empty());
}

#[tokio::test]
async fn restop_during_resume_keeps_rest_queued() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.97, t(12, 0), false)]).await;
    {
        let mut s = env.backend.sessions.lock().unwrap();
        s.push(session("s1", "sdk1", "sonnet", SessionStatus::Idle));
        s.push(session("s2", "sdk2", "sonnet", SessionStatus::Idle));
    }
    let stop = ClaudeStop::load(cfg(), dir.path());
    let dyn_env: Arc<dyn StopEnv> = env.clone();
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(10, 0)).await;
    let msg = |p: &str| OutgoingMessage { display_text: p.into(), with_context: false, prompt: p.into(), images: vec![], attachments: vec![] };
    stop.gate(&env.backend.session("s1").unwrap(), true, &msg("один"), t(10, 1)).await.unwrap();
    stop.gate(&env.backend.session("s2").unwrap(), true, &msg("два"), t(10, 2)).await.unwrap();
    // После сброса первая же отправка снова доводит окно до порога (цифры свежие, сброс впереди).
    env.cliproxy.files.lock().unwrap()[0] = raw_file("a.json", 0.2, t(12, 0), true);
    stop.check(&*env, &env.limits(true).await, t(12, 1)).await;
    env.cliproxy.files.lock().unwrap()[0] = raw_file("a.json", 0.96, Utc::now() + chrono::Duration::hours(5), false);
    stop.clone().run_resume(dyn_env.clone()).await;
    assert_eq!(env.backend.sent.lock().unwrap().clone(), vec![("s1".to_string(), "один".to_string())]);
    let st = stop.snapshot().await;
    assert!(st.stopped_since.is_some());
    assert_eq!(st.queue.len(), 1);
    assert_eq!(st.queue[0].session_id, "s2");
}

#[tokio::test]
async fn override_sends_once_and_redisables_after_turn() {
    let (env, dir) = setup(vec![raw_file("a.json", 0.97, t(12, 0), false)]).await;
    env.backend.sessions.lock().unwrap().push(session("s1", "sdk1", "sonnet", SessionStatus::Idle));
    let stop = ClaudeStop::load(cfg(), dir.path());
    let dyn_env: Arc<dyn StopEnv> = env.clone();
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(10, 0)).await;
    let m = OutgoingMessage { display_text: "срочно".into(), with_context: false, prompt: "срочно".into(), images: vec![], attachments: vec![] };
    stop.override_send(&*env, "s1", m, t(10, 1)).await.unwrap();
    assert_eq!(env.backend.sent.lock().unwrap().len(), 1);
    assert_eq!(env.cliproxy.calls.lock().unwrap().last(), Some(&("a.json".to_string(), false)));
    // Ход идёт — учётка включена; закончился — снова выключена, обход разовый.
    env.backend.set_status("s1", SessionStatus::Running);
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(10, 2)).await;
    assert_eq!(env.cliproxy.calls.lock().unwrap().last(), Some(&("a.json".to_string(), false)));
    env.backend.set_status("s1", SessionStatus::Idle);
    stop.tick(dyn_env.clone(), &env.limits(true).await, t(10, 3)).await;
    assert_eq!(env.cliproxy.calls.lock().unwrap().last(), Some(&("a.json".to_string(), true)));
    assert!(stop.snapshot().await.accounts["a.json"].override_session.is_none());
    assert!(stop.stopped_until().await.is_some());
}

// ---------- маршрут сообщения ----------

#[tokio::test]
async fn message_route_rejects_claude_turn_while_stopped() {
    let (url, cliproxy) = fake_cliproxy().await;
    *cliproxy.files.lock().unwrap() = vec![raw_file("a.json", 0.99, Utc::now() + chrono::Duration::hours(2), false)];
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".cli-proxy-api")).unwrap();
    std::fs::write(tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_MANAGEMENT_KEY=mgmt\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[json!({})]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = crate::desk::Desk::new(paths, cfg, Arc::new(env));
    let backend = Arc::new(FakeBackend::default());
    backend.sessions.lock().unwrap().push(session("s1", "sdk1", "claude-sonnet-4-5", SessionStatus::Idle));
    backend.sessions.lock().unwrap().push(session("g1", "sdkg", "gpt-5", SessionStatus::Idle));
    desk.set_claude(backend.clone());
    let stop_env = crate::claude_stop_desk::DeskStopEnv::shared(&desk);
    let info = stop_env.limits(true).await;
    desk.claude_stop.tick(stop_env.clone(), &info, Utc::now()).await;
    assert!(desk.claude_stop.stopped_until().await.is_some());

    let app = crate::app::router(desk.clone()).layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    let http = reqwest::Client::new();
    let base = format!("http://{addr}");
    let r = http.post(format!("{base}/api/claude/sessions/s1/message")).json(&json!({"text": "привет"})).send().await.unwrap();
    assert_eq!(r.status(), 409);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().starts_with("Лимит Claude 95 % — остановлено до"), "{v}");
    assert_eq!((v["claudeStop"].as_bool(), v["queued"].as_bool()), (Some(true), Some(true)));
    assert!(backend.sent.lock().unwrap().is_empty());
    // Модель не Claude — уходит как обычно.
    let r = http.post(format!("{base}/api/claude/sessions/g1/message")).json(&json!({"text": "gpt"})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    // Разовый обход: уходит один ход, очередь этого чата снята, следующий без флага — снова 409.
    let r = http.post(format!("{base}/api/claude/sessions/s1/message")).json(&json!({"text": "срочно", "overrideClaudeStop": true})).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(backend.sent.lock().unwrap().iter().filter(|(id, _)| id == "s1").count(), 1);
    let r = http.post(format!("{base}/api/claude/sessions/s1/message")).json(&json!({"text": "ещё"})).send().await.unwrap();
    assert_eq!(r.status(), 409);
    let status: Value = http.get(format!("{base}/api/claude/stop")).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["stopped"], true);
    assert_eq!(status["accounts"][0]["state"], "stopped");
    assert_eq!(status["queue"].as_array().unwrap().len(), 1);
}

