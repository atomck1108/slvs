//! Переключение моделей против поддельной панели: поддельный бэкенд сессий и поддельные провайдеры
//! (список моделей с отметками, остановка Claude, остывание).

use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex as StdMutex;

use super::*;
use serde_json::json;
use crate::claude_api::{ChatItem, ClaudeBackend, ClaudeError, ClaudeResult, CreateSession, PermissionAnswer, PermissionMode, SessionEvents, StoredSession};

// ---------- поддельный бэкенд ----------

#[derive(Default)]
struct FakeBackend {
    sessions: StdMutex<HashMap<String, SessionState>>,
    /// Сколько сообщений ждёт повтора у сессии (что вернёт `retry_with_model`).
    unanswered: StdMutex<HashMap<String, usize>>,
    calls: StdMutex<Vec<String>>,
    notices: StdMutex<Vec<(String, String)>>,
    sent: StdMutex<Vec<(String, String)>>,
}

impl FakeBackend {
    fn add(&self, s: SessionState) {
        self.sessions.lock().unwrap().insert(s.id.clone(), s);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn notices(&self, id: &str) -> Vec<String> {
        self.notices.lock().unwrap().iter().filter(|(i, _)| i == id).map(|(_, t)| t.clone()).collect()
    }
    fn sent(&self, id: &str) -> Vec<String> {
        self.sent.lock().unwrap().iter().filter(|(i, _)| i == id).map(|(_, t)| t.clone()).collect()
    }
    fn model(&self, id: &str) -> Option<String> {
        self.sessions.lock().unwrap().get(id).and_then(|s| s.model.clone())
    }
}

#[async_trait]
impl ClaudeBackend for FakeBackend {
    async fn create_session(&self, _r: CreateSession) -> ClaudeResult<SessionState> {
        Err(ClaudeError::NotImplemented)
    }
    fn session(&self, id: &str) -> Option<SessionState> {
        self.sessions.lock().unwrap().get(id).cloned()
    }
    fn subscribe(&self, _id: &str) -> ClaudeResult<SessionEvents> {
        Err(ClaudeError::NotImplemented)
    }
    async fn send(&self, id: &str, m: OutgoingMessage) -> ClaudeResult<()> {
        self.sent.lock().unwrap().push((id.into(), m.prompt));
        Ok(())
    }
    async fn answer(&self, _id: &str, _r: &str, _a: PermissionAnswer) -> ClaudeResult<()> {
        Ok(())
    }
    async fn interrupt(&self, _id: &str) -> ClaudeResult<()> {
        Ok(())
    }
    async fn set_mode(&self, _id: &str, _m: PermissionMode) -> ClaudeResult<()> {
        Ok(())
    }
    async fn set_model(&self, id: &str, model: Option<String>) -> ClaudeResult<()> {
        self.calls.lock().unwrap().push(format!("set_model {id} {}", model.clone().unwrap_or_default()));
        if let Some(s) = self.sessions.lock().unwrap().get_mut(id) {
            s.model = model;
        }
        Ok(())
    }
    async fn retry_with_model(&self, id: &str, model: Option<String>) -> ClaudeResult<usize> {
        self.calls.lock().unwrap().push(format!("retry {id} {}", model.clone().unwrap_or_default()));
        if let Some(s) = self.sessions.lock().unwrap().get_mut(id) {
            s.model = model;
        }
        match self.unanswered.lock().unwrap().remove(id) {
            Some(n) => Ok(n),
            None => Err(ClaudeError::Failed("Нечего повторять: модель уже ответила".into())),
        }
    }
    async fn take_unanswered(&self, id: &str) -> ClaudeResult<Option<OutgoingMessage>> {
        self.calls.lock().unwrap().push(format!("take {id}"));
        Ok(self.unanswered.lock().unwrap().remove(id).map(|_| OutgoingMessage {
            display_text: "сорванное".into(),
            with_context: false,
            prompt: "сорванное".into(),
            images: vec![],
            attachments: vec![],
        }))
    }
    async fn post_notice(&self, id: &str, text: &str) -> ClaudeResult<()> {
        self.notices.lock().unwrap().push((id.into(), text.into()));
        Ok(())
    }
    async fn close_session(&self, id: &str) {
        self.calls.lock().unwrap().push(format!("close {id}"));
        if let Some(s) = self.sessions.lock().unwrap().get_mut(id) {
            s.status = SessionStatus::Closed;
        }
    }
    async fn close_all(&self) {}
    fn active_sessions(&self, _p: Option<&str>, _t: TaskFilter<'_>) -> Vec<SessionState> {
        self.sessions.lock().unwrap().values().filter(|s| s.status != SessionStatus::Closed).cloned().collect()
    }
    async fn load_history(&self, sdk: &str, _cwd: &str) -> ClaudeResult<Vec<ChatItem>> {
        // Прежний разговор: просьба владельца и ответ — для выжимки в передаче дел.
        Ok(vec![
            ChatItem::User { id: "u".into(), ts: "2026-12-02T10:00:00Z".into(), text: format!("просьба из {sdk}"), with_context: false, attachments: None, queued: None },
            ChatItem::Assistant { id: "a".into(), ts: "2026-12-02T10:01:00Z".into(), text: "ответ модели".into(), streaming: false, parent_id: None },
        ])
    }
    fn stored_sessions(&self, _p: &str, _t: Option<&str>) -> Vec<StoredSession> {
        vec![]
    }
    fn find_stored_session(&self, _sdk: &str) -> Option<StoredSession> {
        None
    }
    fn stored_session_count(&self, _p: &str, _t: &str) -> usize {
        0
    }
}

// ---------- поддельная панель ----------

/// Перезапуск: старая сессия, роль, модель, `--resume`.
type Restart = (String, Role, Option<String>, Option<String>);
/// Карточка задачи: задача, модель, причина.
type TaskMark = (String, Option<String>, Option<String>);

struct FakeEnv {
    backend: Arc<FakeBackend>,
    models: StdMutex<Vec<ModelEntry>>,
    stopped: AtomicBool,
    allow_paid: AtomicBool,
    restarts: StdMutex<Vec<Restart>>,
    tasks: StdMutex<Vec<TaskMark>>,
    curator: StdMutex<Vec<String>>,
    paused: StdMutex<Vec<(String, Option<String>)>>,
    touched: StdMutex<Vec<String>>,
    pushes: StdMutex<Vec<PushMessage>>,
    n: AtomicUsize,
    fresh: StdMutex<Vec<bool>>,
    /// Ответ проверочного запроса перед возвратом.
    probe_ok: AtomicBool,
    probes: AtomicUsize,
}

impl FakeEnv {
    fn new(models: &[(&str, bool)]) -> Arc<FakeEnv> {
        Arc::new(FakeEnv {
            backend: Arc::new(FakeBackend::default()),
            models: StdMutex::new(models.iter().map(|(id, ok)| entry(id, *ok)).collect()),
            stopped: AtomicBool::new(false),
            allow_paid: AtomicBool::new(false),
            restarts: Default::default(),
            tasks: Default::default(),
            curator: Default::default(),
            paused: Default::default(),
            touched: Default::default(),
            pushes: Default::default(),
            n: AtomicUsize::new(0),
            fresh: Default::default(),
            probe_ok: AtomicBool::new(true),
            probes: AtomicUsize::new(0),
        })
    }
    fn dyn_env(self: &Arc<Self>) -> Arc<dyn FailoverEnv> {
        self.clone()
    }
    fn set_available(&self, id: &str, ok: bool) {
        for m in self.models.lock().unwrap().iter_mut().filter(|m| m.id == id) {
            m.available = ok;
            m.exhausted = (!ok).then(|| "BotHub: баланс исчерпан (ниже нуля)".into());
        }
    }
}

fn entry(id: &str, available: bool) -> ModelEntry {
    let provider = crate::models::provider_of(id, None, None).to_string();
    ModelEntry { id: id.into(), label: None, provider, owned_by: None, accounts: vec![], available, source: "proxy".into(), exhausted: None }
}

#[async_trait]
impl FailoverEnv for FakeEnv {
    fn backend(&self) -> SharedBackend {
        self.backend.clone()
    }
    async fn models(&self) -> Vec<ModelEntry> {
        self.models.lock().unwrap().clone()
    }
    async fn claude_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
    fn allow_paid(&self) -> bool {
        self.allow_paid.load(Ordering::SeqCst)
    }
    fn default_model(&self, _p: &str, _r: Role) -> Option<String> {
        Some("opus".into())
    }
    async fn restart(&self, s: &SessionState, role: Role, model: Option<String>, fresh: bool) -> anyhow::Result<String> {
        self.backend.close_session(&s.id).await;
        self.fresh.lock().unwrap().push(fresh);
        let n = self.n.fetch_add(1, Ordering::SeqCst);
        let id = format!("{}-r{n}", s.id);
        self.restarts.lock().unwrap().push((s.id.clone(), role, model.clone(), s.sdk_session_id.clone()));
        // Новый процесс — слоты окружения под новую модель; новый разговор — без прежнего id CLI.
        let sdk = if fresh { None } else { s.sdk_session_id.clone() };
        self.backend.add(SessionState { id: id.clone(), launch_model: model.clone(), model, status: SessionStatus::Idle, sdk_session_id: sdk, ..s.clone() });
        Ok(id)
    }
    async fn task_switched(&self, _p: &str, task: &str, model: Option<&str>, reason: Option<&str>) {
        self.tasks.lock().unwrap().push((task.into(), model.map(String::from), reason.map(String::from)));
    }
    async fn task_paused(&self, _p: &str, task: &str, reason: Option<&str>) {
        self.paused.lock().unwrap().push((task.into(), reason.map(String::from)));
    }
    async fn curator_note(&self, _p: &str, _t: &str, text: &str) {
        self.curator.lock().unwrap().push(text.into());
    }
    async fn stop_touched(&self, id: &str, _sdk: Option<&str>) {
        self.touched.lock().unwrap().push(id.into());
    }
    fn emit(&self, _e: DeskEvent) {}
    async fn push(&self, m: PushMessage) {
        self.pushes.lock().unwrap().push(m);
    }
    async fn probe(&self, _model: Option<&str>) -> bool {
        self.probes.fetch_add(1, Ordering::SeqCst);
        self.probe_ok.load(Ordering::SeqCst)
    }
}

fn session(id: &str, model: &str) -> SessionState {
    SessionState {
        id: id.into(),
        sdk_session_id: Some(format!("sdk-{id}")),
        project_id: "gearsmiths".into(),
        task_key: None,
        coordinator: false,
        title: format!("Чат {id}"),
        status: SessionStatus::Running,
        permission_mode: None,
        model: Some(model.into()),
        cwd: "/w".into(),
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

fn trig(kind: &str, provider: &str) -> FailoverTrigger {
    FailoverTrigger {
        kind: kind.into(),
        provider: provider.into(),
        label: desk_claude::exhaustion::route_label(provider).into(),
        reason: match kind {
            "rate_limit" => "лимит до 17:40".into(),
            "model_unavailable" => "модель недоступна".into(),
            "server_errors" => "ошибки сервера (HTTP 502) 3 раза подряд".into(),
            _ => "баланс исчерпан (ниже нуля)".into(),
        },
        detail: String::new(),
        until: None,
        at: iso(Utc::now()),
    }
}

/// Движок без паузы перед возвратом (`returnHoldMinutes: 0`) — шаги проверяются сразу.
fn engine(cfg: FailoverConfig) -> (tempfile::TempDir, Arc<Failover>) {
    engine_hold(FailoverConfig { return_hold_mins: 0, ..cfg })
}

/// Движок как есть (с паузой перед возвратом из `cfg`).
fn engine_hold(cfg: FailoverConfig) -> (tempfile::TempDir, Arc<Failover>) {
    let tmp = tempfile::tempdir().unwrap();
    let f = Failover::load(FailoverConfig { batch_secs: 0, ..cfg }, tmp.path());
    (tmp, f)
}

fn changes(f: &Failover) -> usize {
    f.snapshot().events.iter().filter(|e| e.kind == "switch" || e.kind == "return").count()
}

fn idle(env: &FakeEnv, id: &str) {
    env.backend.sessions.lock().unwrap().get_mut(id).unwrap().status = SessionStatus::Idle;
}

// ---------- без скачков модели ----------

#[tokio::test]
async fn no_return_during_hold_and_only_after_successful_probe() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine_hold(FailoverConfig { chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "cursor")).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"));
    idle(&env, "s");
    // Остывание кончилось сразу (провайдер «снова OK») — но 30 минут после переключения не возвращаемся.
    f.update(|st| st.cooldowns.clear());
    for _ in 0..5 {
        f.tick(env.dyn_env()).await;
        f.before_send(env.dyn_env(), &env.backend.session("s").unwrap()).await;
    }
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"), "до returnHoldMinutes — на запасной");
    assert_eq!(env.probes.load(Ordering::SeqCst), 0);
    // Пауза прошла, но проверочный запрос не прошёл — остаёмся.
    f.update(|st| st.switched.iter_mut().for_each(|w| w.at = iso(Utc::now() - chrono::Duration::minutes(31))));
    env.probe_ok.store(false, Ordering::SeqCst);
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"));
    // Проверка прошла — возврат с обычной заметкой.
    env.probe_ok.store(true, Ordering::SeqCst);
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("cursor/gpt-5"));
    assert!(env.backend.notices("s").last().unwrap().contains("возвращено на cursor/gpt-5"));
    let by: Vec<String> = f.snapshot().events.iter().map(|e| e.by.clone()).collect();
    assert_eq!(by, vec!["failover", "return"]);
}

#[tokio::test]
async fn alternating_provider_switches_back_once_then_sticks_to_fallback() {
    // Провайдер чередует OK / 429: переключение, возврат, снова 429 — дальше сессия остаётся на
    // запасной и сама не возвращается (одно уведомление); смен модели за час — не больше трёх.
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    for round in 0..6 {
        let _ = f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "cursor")).await;
        idle(&env, "s");
        f.update(|st| st.cooldowns.clear());
        f.tick(env.dyn_env()).await;
        if let Some(s) = env.backend.sessions.lock().unwrap().get_mut("s") {
            s.status = SessionStatus::Running;
        }
        assert!(changes(&f) <= 3, "раунд {round}: {:?}", f.snapshot().events);
    }
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"), "осталась на запасной");
    assert_eq!(changes(&f), 3);
    assert!(f.snapshot().switched.iter().any(|w| w.sticky));
    assert_eq!(env.pushes.lock().unwrap().iter().filter(|p| p.tag.starts_with("model-sticky")).count(), 1);
    assert!(env.backend.notices("s").iter().any(|n| n.contains("Модель скачет")));
}

#[tokio::test]
async fn claude_oscillating_around_threshold_does_not_flap() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["cursor/gpt-5".into()]), ..Default::default() }, ..Default::default() });
    let mut s = session("s", "cursor/claude-4.5-sonnet");
    s.model = Some("claude-opus-5-5".into());
    s.launch_model = Some("claude-opus-5-5".into());
    env.backend.add(s);
    let mut id = "s".to_string();
    for _ in 0..6 {
        env.stopped.store(true, Ordering::SeqCst);
        if let Outcome::Switched { id: new, .. } = f.on_trigger(env.dyn_env(), &id, stop_trigger(95, None)).await {
            id = new;
        }
        idle(&env, &id);
        env.stopped.store(false, Ordering::SeqCst);
        f.tick(env.dyn_env()).await;
        let live: Vec<String> = env.backend.active_sessions(None, TaskFilter::Any).into_iter().map(|s| s.id).collect();
        if let Some(n) = live.into_iter().next() {
            id = n;
        }
        assert!(changes(&f) <= 3, "{:?}", f.snapshot().events);
    }
    assert_eq!(changes(&f), 3);
    assert_eq!(env.backend.model(&id).as_deref(), Some("cursor/gpt-5"));
}

#[tokio::test]
async fn pinned_model_is_not_returned_automatically() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    f.on_trigger(env.dyn_env(), "s", trig("server_errors", "cursor")).await;
    idle(&env, "s");
    f.set_pinned(&env.backend.session("s").unwrap(), true);
    f.update(|st| st.cooldowns.clear());
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"));
    f.set_pinned(&env.backend.session("s").unwrap(), false);
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("cursor/gpt-5"));
}

const CATALOG: [(&str, bool); 6] =
    [("opus", true), ("claude-opus-5-5", true), ("cursor/gpt-5", true), ("cursor/claude-4.5-sonnet", true), ("bothub/claude-opus-5.5", true), ("gpt-5", true)];

// ---------- цепочки ----------

#[test]
fn config_chains_and_overrides() {
    let cfg = FailoverConfig::from_config(
        &json_v(r#"{"default": ["opus", "cursor/*"], "task": "gpt-5", "returnToPreferred": false, "maxSwitchesPerHour": 2}"#),
        &json_v(r#"[{"id": "kiosk", "models": {"fallback": {"default": ["bothub/*"]}}}, {"id": "x"}]"#),
    );
    assert!(!cfg.return_to_preferred);
    assert_eq!(cfg.max_per_hour, 2);
    let (_tmp, f) = engine(cfg);
    assert_eq!(f.chain(None, Role::Default), (vec!["opus".to_string(), "cursor/*".to_string()], "config"));
    assert_eq!(f.chain(Some("kiosk"), Role::Default).0, vec!["bothub/*"]);
    assert_eq!(f.chain(Some("kiosk"), Role::Task), (vec!["gpt-5".to_string()], "config"));
    assert_eq!(f.chain(None, Role::Curator).1, "auto");
    // Из панели — главнее конфига; сброс возвращает конфиг.
    f.set_chain(Some("kiosk"), Role::Default, Some(vec!["cursor/gpt-5".into(), "cursor/gpt-5".into(), " ".into()]));
    assert_eq!(f.chain(Some("kiosk"), Role::Default), (vec!["cursor/gpt-5".to_string()], "saved"));
    f.set_chain(Some("kiosk"), Role::Default, None);
    assert_eq!(f.chain(Some("kiosk"), Role::Default).1, "config");
    let d = FailoverConfig::from_config(&Value::Null, &Value::Null);
    assert!(d.enabled && d.return_to_preferred && d.max_per_hour == 2 && d.return_hold_mins == 30);
}

fn json_v(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn groups_expand_family_first() {
    let models: Vec<ModelEntry> = CATALOG.iter().map(|(id, ok)| entry(id, *ok)).collect();
    let chain: Vec<String> = DEFAULT_CHAIN.iter().map(|s| s.to_string()).collect();
    let e = expand(&chain, Some("opus"), &models);
    // Claude через Cursor группа `cursor/*` не берёт (на шлюзе без шелла и MCP).
    assert_eq!(e, ["opus", "cursor/gpt-5", "bothub/claude-opus-5.5", "gpt-5"]);
    assert_eq!(expand(&["cursor/*".to_string()], Some("gpt-5"), &models), ["cursor/gpt-5"]);
}

// ---------- поводы ----------

#[tokio::test]
async fn each_trigger_picks_next_model() {
    for (kind, from, provider) in [
        ("exhausted", "cursor/claude-4.5-sonnet", "cursor"),
        ("rate_limit", "cursor/claude-4.5-sonnet", "cursor"),
        ("server_errors", "cursor/claude-4.5-sonnet", "cursor"),
        ("model_unavailable", "cursor/claude-4.5-sonnet", "cursor"),
    ] {
        let env = FakeEnv::new(&CATALOG);
        if kind == "exhausted" {
            // `provider_health` уже пометил Cursor (событие исчерпания приходит раньше повода).
            env.set_available("cursor/claude-4.5-sonnet", false);
            env.set_available("cursor/gpt-5", false);
        }
        let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["cursor/*".into(), "gpt-5".into()]), ..Default::default() }, ..Default::default() });
        env.backend.add(session("s", from));
        env.backend.unanswered.lock().unwrap().insert("s".into(), 1);
        let out = f.on_trigger(env.dyn_env(), "s", trig(kind, provider)).await;
        // Провайдер целиком недоступен (исчерпан, 5xx) — мимо всего Cursor; лимит одной модели и
        // «не поддерживается» — следующая модель того же Cursor.
        let want = if kind == "model_unavailable" || kind == "rate_limit" { "cursor/gpt-5" } else { "gpt-5" };
        assert_eq!(out, Outcome::Switched { id: "s".into(), to: Some(want.into()), restarted: false, sent: true }, "{kind}");
        assert_eq!(env.backend.calls(), vec![format!("retry s {want}")], "{kind}");
        let notice = &env.backend.notices("s")[0];
        assert!(notice.contains("→ переключено на") && notice.ends_with(want), "{kind}: {notice}");
        let st = f.snapshot();
        assert_eq!(st.switched[0].preferred.as_deref(), Some(from));
        assert_eq!(st.events.last().unwrap().kind, "switch");
        assert_eq!(env.pushes.lock().unwrap().len(), 1, "{kind}: уведомление");
    }
}

#[tokio::test]
async fn paid_skipped_without_allow_paid() {
    // Встроенная цепочка (`auto`): BotHub только с `router.allowPaid`.
    let env = FakeEnv::new(&[("cursor/gpt-5", false), ("bothub/claude-opus-5.5", true), ("gpt-5", true)]);
    let (_tmp, f) = engine(FailoverConfig::default());
    env.backend.add(session("s", "gpt-5"));
    env.backend.unanswered.lock().unwrap().insert("s".into(), 1);
    env.stopped.store(true, Ordering::SeqCst);
    assert_eq!(f.chain(None, Role::Default).1, "auto");
    // Claude остановлен, Cursor исчерпан, BotHub без согласия — переключиться не на что.
    assert_eq!(f.on_trigger(env.dyn_env(), "s", trig("server_errors", "other")).await, Outcome::NoTarget);
    let v = f.view(&*env, None).await;
    let chat = &v["chains"][0];
    let bothub = chat["expanded"].as_array().unwrap().iter().find(|e| e["id"] == "bothub/claude-opus-5.5").unwrap();
    assert!(bothub["reason"].as_str().unwrap().contains("router.allowPaid"), "{bothub}");
    assert_eq!((chat["hasBothub"].as_bool(), chat["paidConsent"].as_bool()), (Some(true), Some(false)));

    let chain = Chains { default: Some(vec!["bothub/*".into(), "cursor/gpt-5".into()]), ..Default::default() };
    let env = FakeEnv::new(&CATALOG);
    env.allow_paid.store(true, Ordering::SeqCst);
    let (_tmp, f) = engine(FailoverConfig { chains: chain, ..Default::default() });
    env.backend.add(session("s", "gpt-5"));
    let out = f.on_trigger(env.dyn_env(), "s", trig("server_errors", "other")).await;
    assert!(matches!(&out, Outcome::Switched { to: Some(t), .. } if t == "bothub/claude-opus-5.5"), "{out:?}");
    // Повторять было нечего — «продолжай с того места».
    assert_eq!(env.backend.sent("s"), vec![format!("[S.L.V.S.] {}", FailoverConfig::default().continue_text)]);
}

fn bothub_copy(id: &str) -> ModelEntry {
    ModelEntry { owned_by: Some("bothub".into()), ..entry(id, true) }
}

/// Живой список 23.11: BotHub отдаёт модели и с префиксом, и без (`owned_by: bothub`).
fn live_models() -> Vec<ModelEntry> {
    vec![
        entry("opus", true),
        entry("bothub/gpt-6.2", true),
        entry("bothub/gpt-oss-120b", true),
        entry("cursor/grok-4.7-medium", true),
        bothub_copy("gpt-oss-120b"),
        bothub_copy("gpt-6.2-sol"),
        entry("apikey-fan/claude-sonnet-5-5", true),
    ]
}

/// Цепочка владельца `[opus, bothub/*, cursor/grok-4.7-medium, …]` при выключенном `allowPaid`:
/// BotHub, поставленный в неё явно, берётся (это и есть согласие на оплату по факту); без BotHub
/// в цепочке — Cursor. «Авто» и доска (`usable`) по-прежнему без BotHub.
#[tokio::test]
async fn owner_chain_with_bothub_needs_no_allow_paid() {
    let owner: Vec<String> = ["opus", "bothub/*", "cursor/grok-4.7-medium", "cursor/*", "*"].map(String::from).to_vec();
    for (chain, want) in [(owner.clone(), "bothub/gpt-6.2"), (vec!["opus".into(), "cursor/grok-4.7-medium".into()], "cursor/grok-4.7-medium")] {
        let env = FakeEnv::new(&[]);
        *env.models.lock().unwrap() = live_models();
        let (_tmp, f) = engine(FailoverConfig::default());
        for role in Role::ALL {
            f.set_chain(None, role, Some(chain.clone()));
        }
        let mut s = session("s", "opus");
        s.launch_model = Some("opus".into());
        env.backend.add(s);
        let out = f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "claude")).await;
        assert!(matches!(&out, Outcome::Switched { to: Some(t), .. } if t == want), "{chain:?}: {out:?}");
        let v = f.view(&*env, None).await;
        let has = chain.iter().any(|e| e.starts_with("bothub"));
        assert_eq!((v["chains"][0]["hasBothub"].as_bool(), v["chains"][0]["paidConsent"].as_bool()), (Some(has), Some(has)));
        // Доска и маршрутизатор: строго по `allowPaid` — BotHub не предлагается.
        let usable = f.usable(&*env, "p", Role::Task).await;
        assert!(!usable.iter().any(|m| m.starts_with("bothub/")), "{usable:?}");
        assert!(f.unavailable_now(&*env, Some("bothub/gpt-6.2"), Role::Task).await.is_some());
        // Ручные модели (отбор списка, лимит 50 моделей маршрута): группы в них не попадают.
        assert!(!f.named_models().iter().any(|m| m.ends_with('*')), "{:?}", f.named_models());
    }
}

/// Ключ APIKeyFan — свой маршрут: ни `*`, ни `claude/*` его не берут, явная `apikey-fan/*` —
/// только его модели.
#[test]
fn apikey_fan_group_is_explicit_only() {
    let models = vec![entry("claude-opus-5-5", true), entry("apikey-fan/claude-opus-5-5", true), entry("apikey-fan/claude-sonnet-5-5", true), entry("gpt-5", true)];
    let fan = |e: &[String]| e.iter().filter(|m| m.starts_with("apikey-fan/")).count();
    assert_eq!(fan(&expand(&["*".to_string()], None, &models)), 0);
    assert_eq!(expand(&["claude/*".to_string()], None, &models), vec!["claude-opus-5-5"]);
    let e = expand(&["apikey-fan/*".to_string()], None, &models);
    assert_eq!((e.len(), fan(&e)), (2, 2), "{e:?}");
}

/// Хвост `*` после обоих провайдеров: без копий BotHub без префикса (`gpt-oss-120b` попадала
/// первой — «120b» читалось как версия), модели без инструментов помечены и пропускаются.
#[tokio::test]
async fn tail_skips_bothub_copies_and_models_without_tools() {
    let mut models = live_models();
    models.push(entry("mistral-small-3", true));
    models.push(entry("gpt-5", true));
    let e = expand(&["*".to_string()], None, &models);
    assert!(!e.iter().any(|m| m == "gpt-oss-120b" || m == "gpt-6.2-sol"), "{e:?}");
    // Ключ APIKeyFan — свой маршрут: в хвост «другие провайдеры» он не попадает.
    assert!(!e.iter().any(|m| m.starts_with("apikey-fan/")), "{e:?}");
    assert_eq!(generation("gpt-oss-120b"), Vec::<u32>::new());
    assert_eq!(generation("qwen3-235b-a22b-2507"), vec![3]);
    assert_eq!(generation("mixtral-8x7b-instruct"), Vec::<u32>::new());
    assert_eq!(generation("claude-4.5-sonnet"), vec![4, 5]);
    assert_eq!(generation("gpt-4o"), vec![4]);
    // Копия BotHub, названная в цепочке явно, — платная, и с остыванием всего BotHub.
    let cooldowns = BTreeMap::new();
    let av = Availability { models: &models, claude_stopped: true, allow_paid: false, cooldowns: &cooldowns, no_tools: &["mistral-small".to_string()], now: Utc::now() };
    assert!(av.unavailable(Some("gpt-oss-120b"), Role::Default).unwrap().contains("allowPaid"));
    assert_eq!(av.unavailable(Some("mistral-small-3"), Role::Default).as_deref(), Some("без вызова инструментов"));
    let tail = ["mistral-small-3".to_string(), "gpt-5".to_string()];
    assert_eq!(pick(&tail, Some("opus"), None, Role::Default, &av).as_deref(), Some("gpt-5"));

    let env = FakeEnv::new(&[]);
    *env.models.lock().unwrap() = models;
    let (_tmp, f) = engine(FailoverConfig { no_tools: vec!["mistral-small".into()], ..Default::default() });
    f.set_chain(None, Role::Default, Some(vec!["opus".into(), "*".into()]));
    let v = f.view(&*env, None).await;
    let tail = v["chains"][0]["expanded"].as_array().unwrap().clone();
    let reason = |id: &str| tail.iter().find(|e| e["id"] == id).map(|e| e["reason"].clone());
    assert_eq!(reason("mistral-small-3"), Some(json!("без вызова инструментов")));
    assert_eq!(reason("gpt-oss-120b"), None, "копии BotHub в хвосте нет");
}

#[test]
fn allow_paid_saved_to_personal_config_layer() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("desk.config.json");
    std::fs::write(&file, r#"{"ui": {"renderMode": "gpu"}, "router": {"timeoutSeconds": 30}}"#).unwrap();
    crate::failover_desk::save_allow_paid(tmp.path(), true).unwrap();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v["router"], json!({"timeoutSeconds": 30, "allowPaid": true}));
    assert_eq!(v["ui"]["renderMode"], "gpu");
    assert!(crate::model_router::RouterConfig::from_config(&v["router"]).allow_paid);
}

#[tokio::test]
async fn exhausted_provider_skipped_and_nothing_left() {
    let env = FakeEnv::new(&[("cursor/gpt-5", true), ("bothub/gpt-5", false)]);
    env.allow_paid.store(true, Ordering::SeqCst);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["bothub/*".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    let out = f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "cursor")).await;
    assert_eq!(out, Outcome::NoTarget);
    assert!(env.backend.notices("s")[0].contains("переключиться не на что"));
    assert!(env.backend.calls().is_empty());
    assert_eq!(f.snapshot().events[0].kind, "none");
    // Cursor на остывании до сброса: выбор модели и маршрутизатор его не видят.
    let mut models = vec![entry("cursor/gpt-5", true), entry("gpt-5", true)];
    f.annotate(&mut models);
    assert!(!models[0].available && models[1].available);
    assert!(models[0].exhausted.as_deref().unwrap().starts_with("Модель недоступна у провайдера Cursor"));
}

#[tokio::test]
async fn crossing_subscription_restarts_with_resume_and_resends_once() {
    let env = FakeEnv::new(&CATALOG);
    env.stopped.store(true, Ordering::SeqCst);
    let (_tmp, f) = engine(FailoverConfig::default());
    env.backend.add(session("s", "opus"));
    env.backend.unanswered.lock().unwrap().insert("s".into(), 1);
    let out = f.on_trigger(env.dyn_env(), "s", stop_trigger(95, Some("2026-11-14T17:40:00Z"))).await;
    let Outcome::Switched { id, to, restarted, sent } = out else { panic!("{out:?}") };
    assert!(restarted && sent);
    // Claude через Cursor группа `cursor/*` не берёт — первым идёт GPT у Cursor.
    assert_eq!(to.as_deref(), Some("cursor/gpt-5"));
    // Старый процесс закрыт, разговор поднят с --resume на новой модели — слоты окружения под неё.
    let restarts = env.restarts.lock().unwrap().clone();
    assert_eq!(restarts, vec![("s".to_string(), Role::Default, to.clone(), Some("sdk-s".to_string()))]);
    assert_eq!(desk_claude::model_env::slot_env(to.as_deref().unwrap()).len(), desk_claude::model_env::SLOT_VARS.len());
    assert!(env.backend.calls().contains(&"take s".to_string()));
    assert!(!env.backend.calls().iter().any(|c| c.starts_with("retry")));
    // Сорванное сообщение — один раз и уже в новой сессии; заметка — там же.
    assert_eq!(env.backend.sent(&id), vec!["сорванное"]);
    assert!(env.backend.sent("s").is_empty());
    let notice = &env.backend.notices(&id)[0];
    assert!(notice.starts_with("Claude недоступен (лимит 95 % до ") && notice.ends_with("→ переключено на cursor/gpt-5"), "{notice}");
    // Остановка Claude этот чат после сброса не продолжает.
    assert_eq!(env.touched.lock().unwrap().clone(), vec!["s".to_string()]);

    // Окно сброшено — между ходами сессия возвращается на свою модель (снова перезапуск).
    f.tick(env.dyn_env()).await;
    assert_eq!(env.restarts.lock().unwrap().len(), 1, "Claude ещё стоит");
    env.stopped.store(false, Ordering::SeqCst);
    f.tick(env.dyn_env()).await;
    let restarts = env.restarts.lock().unwrap().clone();
    assert_eq!(restarts.len(), 2);
    assert_eq!((restarts[1].0.as_str(), restarts[1].2.as_deref()), (id.as_str(), Some("opus")));
    let back = format!("{id}-r1");
    assert_eq!(env.backend.notices(&back), vec!["Claude снова доступен → возвращено на opus"]);
    assert!(env.backend.sent(&back).is_empty(), "возврат ничего не отправляет");
    let st = f.snapshot();
    assert!(st.switched.is_empty());
    assert_eq!(st.events.last().unwrap().kind, "return");
}

#[tokio::test]
async fn return_waits_for_turn_boundary_and_uses_set_model() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    env.backend.unanswered.lock().unwrap().insert("s".into(), 2);
    f.on_trigger(env.dyn_env(), "s", trig("server_errors", "cursor")).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"));
    // Остывание кончилось, но ход идёт — ждём.
    f.update(|st| st.cooldowns.clear());
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"));
    env.backend.sessions.lock().unwrap().get_mut("s").unwrap().status = SessionStatus::Idle;
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("cursor/gpt-5"));
    assert!(env.backend.notices("s").last().unwrap().ends_with("→ возвращено на cursor/gpt-5"));
    assert!(env.restarts.lock().unwrap().is_empty());
    // returnToPreferred: false — остаётся на запасной.
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { return_to_preferred: false, chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    let mut s = session("s", "cursor/gpt-5");
    s.status = SessionStatus::Idle;
    env.backend.add(s);
    f.on_trigger(env.dyn_env(), "s", trig("model_unavailable", "cursor")).await;
    f.update(|st| st.cooldowns.clear());
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("gpt-5"));
}

#[tokio::test]
async fn switches_are_capped_per_hour() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { max_per_hour: 2, chains: Chains { default: Some(vec!["gpt-5".into(), "cursor/gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    // Две модели по очереди ломаются: туда-обратно не дольше лимита.
    assert!(matches!(f.on_trigger(env.dyn_env(), "s", trig("model_unavailable", "cursor")).await, Outcome::Switched { .. }));
    f.update(|st| st.cooldowns.clear());
    assert!(matches!(f.on_trigger(env.dyn_env(), "s", trig("model_unavailable", "other")).await, Outcome::Switched { .. }));
    f.update(|st| st.cooldowns.clear());
    assert_eq!(f.on_trigger(env.dyn_env(), "s", trig("model_unavailable", "cursor")).await, Outcome::Capped);
    assert!(env.backend.notices("s").last().unwrap().contains("больше не переключаю"));
    assert_eq!(f.snapshot().events.iter().filter(|e| e.kind == "switch").count(), 2);
}

#[tokio::test]
async fn board_task_switch_notes_curator_and_card() {
    let env = FakeEnv::new(&[("opus", true), ("cursor/text-embedding-3", true), ("gpt-5", true)]);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { task: Some(vec!["cursor/text-embedding-3".into(), "gpt-5".into()]), ..Default::default() }, ..Default::default() });
    let mut s = session("a", "opus");
    s.task_key = Some("board:t1".into());
    env.backend.add(s);
    env.backend.unanswered.lock().unwrap().insert("a".into(), 1);
    let out = f.on_trigger(env.dyn_env(), "a", trig("rate_limit", "claude")).await;
    // Модель без инструментов агенту не годится; через границу подписки — перезапуск задачи.
    let Outcome::Switched { to, restarted: true, .. } = out else { panic!("{out:?}") };
    assert_eq!(to.as_deref(), Some("gpt-5"));
    assert_eq!(env.restarts.lock().unwrap()[0].1, Role::Task);
    let tasks = env.tasks.lock().unwrap().clone();
    assert_eq!(tasks[0].0, "t1");
    assert_eq!(tasks[0].1.as_deref(), Some("gpt-5"));
    assert!(tasks[0].2.as_deref().unwrap().starts_with("Claude недоступен (лимит до 17:40)"));
    assert_eq!(env.curator.lock().unwrap()[0], "агент переключён на модель gpt-5: Claude недоступен (лимит до 17:40)");
    assert_eq!(f.snapshot().events[0].task_id.as_deref(), Some("t1"));
}

#[tokio::test]
async fn one_notification_per_batch() {
    let env = FakeEnv::new(&CATALOG);
    let tmp = tempfile::tempdir().unwrap();
    let f = Failover::load(FailoverConfig { batch_secs: 1, chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() }, tmp.path());
    for id in ["a", "b", "c"] {
        env.backend.add(session(id, "cursor/gpt-5"));
        f.on_trigger(env.dyn_env(), id, trig("server_errors", "cursor")).await;
    }
    assert!(env.pushes.lock().unwrap().is_empty());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let pushes = env.pushes.lock().unwrap().clone();
    assert_eq!(pushes.len(), 1);
    assert_eq!(pushes[0].title, "Модели переключены: 3 сессий");
    assert!(pushes[0].body.ends_with("→ gpt-5"), "{}", pushes[0].body);
}

#[tokio::test]
async fn owner_choice_and_disabled() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { enabled: false, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    assert_eq!(f.on_trigger(env.dyn_env(), "s", trig("server_errors", "cursor")).await, Outcome::Skipped);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    f.on_trigger(env.dyn_env(), "s", trig("server_errors", "cursor")).await;
    assert_eq!(f.snapshot().switched.len(), 1);
    // Владелец сам выбрал модель — возвращать не нужно.
    f.forget("s");
    assert!(f.snapshot().switched.is_empty());
}

#[tokio::test]
async fn second_trigger_for_same_outage_is_ignored() {
    // Ошибка в ходе и остановка Claude об одном и том же: второй повод не перезапускает сессию ещё раз.
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig::default());
    let s = session("s", "opus");
    env.backend.add(s.clone());
    assert!(matches!(f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "claude")).await, Outcome::Switched { restarted: true, .. }));
    assert_eq!(f.switch(env.dyn_env(), &s, stop_trigger(95, None), None).await, Outcome::Skipped);
    assert_eq!(env.restarts.lock().unwrap().len(), 1);
    // Без перезапуска: модель уже другая — повод о прежнем провайдере её не касается.
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    f.on_trigger(env.dyn_env(), "s", trig("server_errors", "cursor")).await;
    let before = env.backend.calls().len();
    assert_eq!(f.on_trigger(env.dyn_env(), "s", trig("exhausted", "cursor")).await, Outcome::Skipped);
    assert_eq!(env.backend.calls().len(), before);
}

/// Куратор с разговором больше окна запасной модели: новый разговор (`fresh`), а не `--resume`;
/// влезает — как раньше, смена модели без перезапуска. Обычный чат — тоже новый разговор, и первое
/// сообщение несёт выжимку прежней ленты.
#[tokio::test]
async fn small_window_fallback_starts_fresh_with_digest() {
    let env = FakeEnv::new(&[("cursor/claude-4.5-sonnet", true), ("cursor/gpt-4o", true)]);
    let cfg = FailoverConfig { chains: Chains { curator: Some(vec!["cursor/gpt-4o".into()]), default: Some(vec!["cursor/gpt-4o".into()]), ..Default::default() }, ..Default::default() };
    let (_tmp, f) = engine(cfg);
    // Куратор на cursor/claude (без границы подписки): 150k контекста, у gpt-4o окно 128k.
    let mut cur = session("c", "cursor/claude-4.5-sonnet");
    cur.coordinator = true;
    cur.context_tokens = Some(150_000);
    env.backend.add(cur);
    let out = f.on_trigger(env.dyn_env(), "c", trig("model_unavailable", "cursor")).await;
    let Outcome::Switched { restarted: true, .. } = out else { panic!("{out:?}") };
    assert_eq!(env.fresh.lock().unwrap().as_slice(), &[true]);
    // Небольшой разговор куратора — смена модели на ходу, сообщение собирает панель (take + set_model + send).
    let mut small = session("d", "cursor/claude-4.5-sonnet");
    small.coordinator = true;
    small.context_tokens = Some(20_000);
    env.backend.add(small);
    let out = f.on_trigger(env.dyn_env(), "d", trig("model_unavailable", "cursor")).await;
    let Outcome::Switched { restarted: false, sent: true, .. } = out else { panic!("{out:?}") };
    let calls = env.backend.calls();
    assert!(calls.contains(&"take d".to_string()) && calls.contains(&"set_model d cursor/gpt-4o".to_string()), "{calls:?}");
    assert!(!calls.iter().any(|c| c.starts_with("retry d")), "{calls:?}");
    // Обычный чат с тем же большим контекстом — тоже новый разговор, с выжимкой прежнего.
    let mut chat = session("e", "cursor/claude-4.5-sonnet");
    chat.context_tokens = Some(150_000);
    env.backend.add(chat);
    let out = f.on_trigger(env.dyn_env(), "e", trig("model_unavailable", "cursor")).await;
    let Outcome::Switched { restarted: true, sent: true, .. } = out else { panic!("{out:?}") };
    assert_eq!(env.fresh.lock().unwrap().as_slice(), &[true, true]);
    let sent = env.backend.sent("e-r1");
    assert_eq!(sent.len(), 1, "{sent:?}");
    let h = &sent[0];
    assert!(h.starts_with("[S.L.V.S. — передача дел]"), "{h}");
    assert!(h.contains(desk_claude::oversize::TURNS_HEADING) && h.contains("просьба из sdk-e") && h.contains("ответ модели"), "{h}");
}

#[test]
fn context_windows_table_and_overrides() {
    let c = FailoverConfig::from_config(&json!({ "contextWindows": { "gpt-5-mini": 128000 } }), &json!([]));
    assert_eq!(c.context_window("cursor/gpt-5-mini"), Some(128_000));
    assert_eq!(c.context_window("cursor/gpt-5"), Some(400_000));
    assert_eq!(c.context_window("opus"), Some(200_000));
    assert_eq!(c.context_window("bothub/claude-sonnet-4.5"), Some(200_000));
    assert_eq!(c.context_window("gemini-2.5-pro"), Some(1_000_000));
    assert_eq!(c.context_window("cursor/gpt-4o"), Some(128_000));
    assert_eq!(c.context_window("mystery-model"), None);
    assert!(c.fresh_on_small_context);
}

// ---------- запрос слишком большой и модель запуска ----------

fn too_large(provider: &str) -> FailoverTrigger {
    desk_claude::failover::detect("API Error: 400 executor envelope exceeds 4 MiB", None, Some(&format!("{provider}/x"))).unwrap()
}

#[tokio::test]
async fn envelope_rolls_fresh_on_same_model_then_fails_over() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig::default());
    env.backend.add(session("s", "cursor/claude-4.5-sonnet"));
    env.backend.unanswered.lock().unwrap().insert("s".into(), 1);
    let t = too_large("cursor");
    assert_eq!(t.kind, CONTEXT_TOO_LARGE);
    let out = f.on_trigger(env.dyn_env(), "s", t.clone()).await;
    let Outcome::Switched { id, to, restarted, sent } = out else { panic!("{out:?}") };
    // Та же модель, новый разговор (fresh), сообщение — один раз, в новой сессии.
    assert!(restarted && sent);
    assert_eq!(to.as_deref(), Some("cursor/claude-4.5-sonnet"));
    assert_eq!(env.fresh.lock().unwrap().clone(), vec![true]);
    assert_eq!(env.backend.sent(&id).len(), 1);
    assert!(env.backend.sent(&id)[0].ends_with("сорванное"));
    assert!(env.backend.sent("s").is_empty());
    let notice = &env.backend.notices(&id)[0];
    assert!(notice.starts_with("Запрос слишком большой для Cursor → разговор начат заново"), "{notice}");
    assert_eq!(f.snapshot().events.last().unwrap().kind, "fresh");
    // Модель не «остывает» и не считается переключением.
    assert!(f.snapshot().cooldowns.is_empty());
    assert_eq!(f.switches_last_hour(&env.backend.session(&id).unwrap()), 0);

    // В новом разговоре снова слишком большой — уже смена модели по цепочке.
    env.backend.unanswered.lock().unwrap().insert(id.clone(), 1);
    let out = f.on_trigger(env.dyn_env(), &id, t).await;
    let Outcome::Switched { to, .. } = out else { panic!("{out:?}") };
    assert_ne!(to.as_deref(), Some("cursor/claude-4.5-sonnet"));
}

#[tokio::test]
async fn crossing_is_judged_by_launch_model() {
    // Чат показывает модель подписки полным id, но процесс запущен на cursor/… (слоты — Cursor):
    // переход на `opus` без перезапуска ушёл бы в Cursor через ANTHROPIC_DEFAULT_OPUS_MODEL.
    let env = FakeEnv::new(&[("claude-sonnet-4-5", true), ("opus", true), ("cursor/gpt-5", true)]);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["claude-sonnet-4-5".into(), "opus".into()]), ..Default::default() }, ..Default::default() });
    let mut s = session("s", "claude-sonnet-4-5");
    s.launch_model = Some("cursor/gpt-5".into());
    env.backend.add(s.clone());
    env.backend.unanswered.lock().unwrap().insert("s".into(), 1);
    assert!(needs_restart(&s, s.model.as_deref(), Some("opus")));
    let out = f.on_trigger(env.dyn_env(), "s", trig("model_unavailable", "claude")).await;
    let Outcome::Switched { id, to, restarted, .. } = out else { panic!("{out:?}") };
    assert_eq!(to.as_deref(), Some("opus"));
    assert!(restarted, "перезапуск, а не set_model");
    assert!(!env.backend.calls().iter().any(|c| c.starts_with("set_model") || c.starts_with("retry")), "{:?}", env.backend.calls());
    assert_eq!(env.backend.session(&id).unwrap().launch_model.as_deref(), Some("opus"));

    // Тот же процесс на подписке — по-прежнему без перезапуска.
    let mut same = session("x", "claude-sonnet-4-5");
    same.launch_model = Some("claude-sonnet-4-5".into());
    assert!(!needs_restart(&same, same.model.as_deref(), Some("opus")));
}

#[tokio::test]
async fn return_after_failover_restarts_by_launch_model() {
    // После перезапуска панели сессия поднята на запасной cursor/… (запись о переключении жива):
    // возврат на opus — перезапуском под слоты opus, а не `set_model` в процессе Cursor.
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig::default());
    env.backend.add(session("s", "opus"));
    env.backend.unanswered.lock().unwrap().insert("s".into(), 1);
    env.stopped.store(true, Ordering::SeqCst);
    let Outcome::Switched { id, .. } = f.on_trigger(env.dyn_env(), "s", stop_trigger(95, None)).await else { panic!() };
    // Как после `init` CLI: модель в состоянии показана алиасом, процесс — на Cursor.
    {
        let mut ss = env.backend.sessions.lock().unwrap();
        let st = ss.get_mut(&id).unwrap();
        st.model = Some("claude-opus-5-5".into());
        st.status = SessionStatus::Idle;
    }
    env.stopped.store(false, Ordering::SeqCst);
    f.tick(env.dyn_env()).await;
    let restarts = env.restarts.lock().unwrap().clone();
    assert_eq!(restarts.len(), 2, "{restarts:?}");
    assert_eq!(restarts[1].2.as_deref(), Some("opus"));
    assert!(!env.backend.calls().iter().any(|c| c.starts_with("set_model")), "{:?}", env.backend.calls());
}

#[test]
fn images_are_not_carried_into_fresh_conversation() {
    let m = OutgoingMessage {
        display_text: "вот".into(),
        with_context: false,
        prompt: "вот".into(),
        images: vec![crate::claude_api::InlineImage { mime: "image/png".into(), data: "AAAA".into() }],
        attachments: vec![crate::claude_api::ChatAttachment { name: "s.png".into(), image: true, url: "/data/uploads/p/s.png".into(), note: None }],
    };
    let out = without_images(m);
    assert!(out.images.is_empty());
    assert!(out.prompt.contains("/data/uploads/p/s.png"), "{}", out.prompt);
}

#[tokio::test]
async fn task_agent_too_large_rolls_fresh_and_resends_phase_once() {
    let env = FakeEnv::new(&CATALOG);
    let (_tmp, f) = engine(FailoverConfig::default());
    let mut s = session("a", "cursor/gpt-5");
    s.task_key = Some("board:t1".into());
    env.backend.add(s);
    env.backend.unanswered.lock().unwrap().insert("a".into(), 1);
    let out = f.on_trigger(env.dyn_env(), "a", too_large("cursor")).await;
    let Outcome::Switched { id, to, restarted, sent } = out else { panic!("{out:?}") };
    assert!(restarted && sent);
    assert_eq!(to.as_deref(), Some("cursor/gpt-5"), "та же модель");
    let restarts = env.restarts.lock().unwrap().clone();
    assert_eq!(restarts.len(), 1);
    assert_eq!(restarts[0].1, Role::Task);
    assert_eq!(env.fresh.lock().unwrap().clone(), vec![true], "новый разговор агента, не --resume");
    // Сорванное сообщение фазы — ровно один раз и в новой сессии.
    assert_eq!(env.backend.sent(&id), vec!["сорванное"]);
    assert!(env.backend.sent("a").is_empty());
    assert!(env.backend.session(&id).unwrap().sdk_session_id.is_none());
}

// ---------- ночной журнал: остывание одной модели, ожидание и продолжение без владельца ----------

/// CLIProxy: все учётки модели на остывании (журнал владельца, 00:56).
fn cooling(model: &str) -> FailoverTrigger {
    let text = format!("API Error: Request rejected (429) · All credentials for model {model} are cooling down (last error: cursor_plugin_error: Cursor stream failed: resource_exhausted) (reset after 29m4s)");
    desk_claude::failover::detect(&text, Some(429), Some(model)).expect("повод")
}

fn expire_cooldowns(f: &Failover) {
    f.update(|st| st.cooldowns.values_mut().for_each(|c| c.until = iso(Utc::now() - chrono::Duration::seconds(1))));
}

#[tokio::test]
async fn cooling_model_is_cooled_alone_and_newest_sibling_taken() {
    let env = FakeEnv::new(&[("cursor/gpt-5", true), ("cursor/gpt-5.5", true), ("cursor/grok-4.7-high", true)]);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["cursor/*".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    let out = f.on_trigger(env.dyn_env(), "s", cooling("cursor/gpt-5")).await;
    // Остыла только эта модель — Cursor в цепочке; из семейства GPT — новейшая.
    assert!(matches!(&out, Outcome::Switched { to: Some(t), .. } if t == "cursor/gpt-5.5"), "{out:?}");
    let st = f.snapshot();
    assert!(!st.cooldowns.contains_key("cursor"), "{:?}", st.cooldowns);
    let c = &st.cooldowns["model:cursor/gpt-5"];
    let left = (parse(&c.until).unwrap() - Utc::now()).num_minutes();
    assert!((28..=29).contains(&left), "до сброса из «reset after 29m4s»: {left}");
    let usable = f.usable(&*env.dyn_env(), "gearsmiths", Role::Default).await;
    assert!(usable.contains(&"cursor/gpt-5.5".to_string()) && usable.contains(&"cursor/grok-4.7-high".to_string()));
    assert!(!usable.contains(&"cursor/gpt-5".to_string()));
}

#[tokio::test]
async fn bothub_upstream_refusal_cools_one_model_not_enough_tokens_whole_route() {
    let env = FakeEnv::new(&[("bothub/x", true), ("bothub/y", true), ("gpt-5", true)]);
    env.allow_paid.store(true, Ordering::SeqCst);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["bothub/*".into(), "gpt-5".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "bothub/x"));
    let text = "Failed to authenticate. API Error: 403 Insufficient account balance";
    assert!(desk_claude::exhaustion::detect(text, Some(403), Some("bothub/x")).is_none(), "не наша учётка");
    let t = desk_claude::failover::detect(text, Some(403), Some("bothub/x")).unwrap();
    let out = f.on_trigger(env.dyn_env(), "s", t).await;
    assert!(matches!(&out, Outcome::Switched { to: Some(m), .. } if m == "bothub/y"), "{out:?}");
    assert!(env.backend.notices("s")[0].starts_with("Модель недоступна у провайдера BotHub"));
    let st = f.snapshot();
    assert!(st.cooldowns.contains_key("model:bothub/x") && !st.cooldowns.contains_key("bothub"));
    // NOT_ENOUGH_TOKENS — пустая учётка: весь BotHub (отметка `provider_health` → список моделей).
    let e = desk_claude::exhaustion::detect("NOT_ENOUGH_TOKENS: Balance is below zero", None, Some("bothub/y")).unwrap();
    assert_eq!(e.provider, "bothub");
    env.set_available("bothub/x", false);
    env.set_available("bothub/y", false);
    let out = f.on_trigger(env.dyn_env(), "s", desk_claude::failover::from_exhausted(&e)).await;
    assert!(matches!(&out, Outcome::Switched { to: Some(m), .. } if m == "gpt-5"), "{out:?}");
}

/// Всё в цепочке недоступно: сессия ждёт и продолжается сама, когда кончится остывание — один раз.
#[tokio::test]
async fn parked_session_continues_by_itself_once_after_cooldown() {
    let env = FakeEnv::new(&[("cursor/claude-4-sonnet", true), ("bothub/x", false)]);
    env.allow_paid.store(true, Ordering::SeqCst);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["bothub/*".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/claude-4-sonnet"));
    assert_eq!(f.on_trigger(env.dyn_env(), "s", cooling("cursor/claude-4-sonnet")).await, Outcome::NoTarget);
    assert!(env.backend.notices("s")[0].contains("Продолжу сам"), "{:?}", env.backend.notices("s"));
    assert_eq!(f.snapshot().parked.len(), 1);
    // Ход ещё идёт (CLI повторяет) — ничего; закончился ошибкой, но остывание не кончилось — ничего.
    f.tick(env.dyn_env()).await;
    idle(&env, "s");
    f.tick(env.dyn_env()).await;
    assert!(env.backend.sent("s").is_empty());
    // Сброс прошёл: проверочный запрос — и «продолжай» на той же модели, без владельца.
    expire_cooldowns(&f);
    env.probe_ok.store(false, Ordering::SeqCst);
    f.tick(env.dyn_env()).await;
    assert!(env.backend.sent("s").is_empty(), "проверка не прошла — ждём");
    env.probe_ok.store(true, Ordering::SeqCst);
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.sent("s"), vec![format!("[S.L.V.S.] {}", FailoverConfig::default().continue_text)]);
    assert_eq!(env.backend.model("s").as_deref(), Some("cursor/claude-4-sonnet"));
    // Одно «продолжай» на срыв.
    for _ in 0..3 {
        f.tick(env.dyn_env()).await;
    }
    assert_eq!(env.backend.sent("s").len(), 1);
    assert!(f.snapshot().parked.is_empty());
}

#[tokio::test]
async fn parked_session_switches_when_a_chain_model_frees_up() {
    let env = FakeEnv::new(&[("cursor/gpt-5", true), ("bothub/x", false)]);
    env.allow_paid.store(true, Ordering::SeqCst);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec!["bothub/*".into()]), ..Default::default() }, ..Default::default() });
    env.backend.add(session("s", "cursor/gpt-5"));
    assert_eq!(f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "cursor")).await, Outcome::NoTarget);
    idle(&env, "s");
    env.set_available("bothub/x", true);
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.model("s").as_deref(), Some("bothub/x"));
    assert_eq!(env.backend.sent("s"), vec![format!("[S.L.V.S.] {}", FailoverConfig::default().continue_text)]);
    f.tick(env.dyn_env()).await;
    assert_eq!(env.backend.sent("s").len(), 1);
    assert!(f.snapshot().parked.is_empty());
}

#[tokio::test]
async fn successful_turn_or_owner_message_cancels_waiting() {
    let env = FakeEnv::new(&[("cursor/gpt-5", true)]);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { default: Some(vec![]), ..Default::default() }, ..Default::default() });
    for id in ["a", "b"] {
        env.backend.add(session(id, "cursor/gpt-5"));
        assert_eq!(f.on_trigger(env.dyn_env(), id, trig("rate_limit", "cursor")).await, Outcome::NoTarget);
        idle(&env, id);
    }
    // CLI сам дотянул ход — продолжать нечего; владелец написал сам — тоже.
    f.turn_ok("a");
    f.before_send(env.dyn_env(), &env.backend.session("b").unwrap()).await;
    expire_cooldowns(&f);
    f.tick(env.dyn_env()).await;
    assert!(env.backend.sent("a").is_empty() && env.backend.sent("b").is_empty());
}

/// Куратор и агент задачи: ход сорвался на запасной, своя модель вернулась — «агент вернулся на
/// свою модель» и сразу «продолжай» (одно), а не тишина до «Продолжи работу» владельца.
#[tokio::test]
async fn return_to_preferred_continues_interrupted_agent_once() {
    for (coordinator, key) in [(true, None), (false, Some("board:81"))] {
        let env = FakeEnv::new(&[("cursor/gpt-5", true), ("cursor/claude-4-sonnet", true)]);
        let (_tmp, f) = engine(FailoverConfig { chains: Chains { curator: Some(vec!["cursor/claude-4-sonnet".into()]), task: Some(vec!["cursor/claude-4-sonnet".into()]), ..Default::default() }, ..Default::default() });
        let mut s = session("s", "cursor/gpt-5");
        s.coordinator = coordinator;
        s.task_key = key.map(String::from);
        env.backend.add(s);
        // 1) своя модель на лимите — запасная, «продолжай» (как в 00:56 журнала).
        assert!(matches!(f.on_trigger(env.dyn_env(), "s", trig("rate_limit", "cursor")).await, Outcome::Switched { .. }));
        assert_eq!(env.backend.sent("s").len(), 1);
        // 2) запасная тоже остыла — переключиться не на что: ждёт.
        assert_eq!(f.on_trigger(env.dyn_env(), "s", cooling("cursor/claude-4-sonnet")).await, Outcome::NoTarget);
        idle(&env, "s");
        f.tick(env.dyn_env()).await;
        assert_eq!(env.backend.sent("s").len(), 1);
        // 3) своя освободилась — возврат и одно «продолжай».
        f.update(|st| st.cooldowns.retain(|k, _| k != "model:cursor/gpt-5"));
        f.tick(env.dyn_env()).await;
        assert_eq!(env.backend.model("s").as_deref(), Some("cursor/gpt-5"));
        assert!(env.backend.notices("s").iter().any(|n| n.contains("возвращено на cursor/gpt-5")));
        assert_eq!(env.backend.sent("s"), vec![format!("[S.L.V.S.] {}", FailoverConfig::default().continue_text); 2], "{key:?}");
        f.tick(env.dyn_env()).await;
        expire_cooldowns(&f);
        f.tick(env.dyn_env()).await;
        assert_eq!(env.backend.sent("s").len(), 2, "без повторов");
        if key.is_some() {
            assert!(env.curator.lock().unwrap().iter().any(|n| n.contains("вернулся на свою модель")));
        }
    }
}

#[test]
fn group_expansion_prefers_newest_generation() {
    let models = vec![entry("cursor/gpt-4.1", true), entry("cursor/claude-4.5-sonnet", true), entry("cursor/gpt-5", true), entry("cursor/gpt-5.5", true), entry("cursor/grok-4.7-high", true)];
    assert_eq!(expand(&["cursor/*".to_string()], Some("gpt-5"), &models), ["cursor/gpt-5.5", "cursor/gpt-5", "cursor/gpt-4.1", "cursor/grok-4.7-high"]);
    // Группа `cursor/*` не выдаёт `cursor/claude-*`, от какой модели ни переключайся.
    for from in [None, Some("claude-sonnet-5-5"), Some("cursor/claude-4-sonnet"), Some("gpt-5")] {
        let e = expand(&["opus".to_string(), "cursor/*".to_string(), "*".to_string()], from, &models);
        assert!(!e.iter().any(|m| m.starts_with("cursor/claude")), "{from:?}: {e:?}");
    }
    // Явно заданная цепочка — как есть.
    assert_eq!(expand(&["cursor/claude-4-sonnet".to_string(), "cursor/*".to_string()], None, &models)[0], "cursor/claude-4-sonnet");
    assert_eq!(generation("bothub/claude-opus-5.5"), vec![5, 5]);
}

#[test]
fn group_expansion_is_capped_per_provider() {
    // 200 моделей Cursor (как в настоящем списке) — группа даёт только десяток новейших.
    let mut models: Vec<ModelEntry> = (1..=200).map(|n| entry(&format!("cursor/model-{n}"), true)).collect();
    models.push(entry("cursor/text-embedding-9", true));
    models.extend((1..=30).map(|n| entry(&format!("bothub/gpt-{n}"), true)));
    let e = expand(&["opus".to_string(), "cursor/*".to_string(), "bothub/*".to_string()], None, &models);
    assert_eq!(e.len(), 1 + GROUP_LIMIT * 2);
    assert_eq!(e[1], "cursor/model-200", "новейшая первой");
    assert_eq!(e[GROUP_LIMIT], "cursor/model-191");
    assert!(!e.iter().any(|m| m.contains("embedding")), "без моделей без разговора");
    assert_eq!(e.iter().filter(|m| m.starts_with("bothub/")).count(), GROUP_LIMIT);
    // Модель, уже взятая явно, место в группе не занимает.
    let e = expand(&["cursor/model-200".to_string(), "cursor/*".to_string()], None, &models);
    assert_eq!(e.len(), 1 + GROUP_LIMIT);
    assert_eq!(e[1], "cursor/model-199");
}

/// Запись о переключении агента задачи находит его и после перезапуска панелью (другая сессия и
/// разговор: `retry_model`, фаза) — иначе возврат на свою модель его пропускал.
#[test]
fn task_switch_record_matches_restarted_session_of_same_task() {
    let mut old = session("s1", "cursor/claude-haiku-5-5-high");
    old.task_key = Some("board:t1".into());
    let w = Switched {
        session_id: old.id.clone(),
        sdk_session_id: old.sdk_session_id.clone(),
        project_id: old.project_id.clone(),
        task_key: old.task_key.clone(),
        role: Role::Task,
        title: old.title.clone(),
        preferred: Some("opus".into()),
        current: old.model.clone(),
        reason: "лимит".into(),
        kind: "rate_limit".into(),
        at: iso(Utc::now()),
        sticky: false,
    };
    let mut fresh = session("s2", "cursor/claude-haiku-5-5-low");
    fresh.task_key = Some("board:t1".into());
    assert!(w.matches(&old) && w.matches(&fresh), "та же задача — та же запись");
    let mut other = session("s3", "cursor/claude-haiku-5-5-low");
    other.task_key = Some("board:t2".into());
    assert!(!w.matches(&other), "другая задача");
    let mut chat = w.clone();
    chat.role = Role::Default;
    chat.task_key = None;
    assert!(!chat.matches(&fresh), "чат — только по сессии или разговору");
}

#[tokio::test]
async fn board_task_pauses_instead_of_weak_fallback() {
    let weak = ["cursor/claude-4.5-sonnet", "cursor/grok-4", "bothub/claude-haiku-4-5", "bothub/gemini-2.5-flash"];
    let mut cat: Vec<(&str, bool)> = vec![("opus", true)];
    cat.extend(weak.iter().map(|m| (*m, true)));
    let env = FakeEnv::new(&cat);
    let (_tmp, f) = engine(FailoverConfig { chains: Chains { task: Some(weak.iter().map(|m| m.to_string()).collect()), ..Default::default() }, ..Default::default() });
    let mut s = session("a", "opus");
    s.task_key = Some("board:t1".into());
    env.backend.add(s);
    assert_eq!(f.on_trigger(env.dyn_env(), "a", trig("rate_limit", "claude")).await, Outcome::NoTarget);
    assert!(env.restarts.lock().unwrap().is_empty() && env.tasks.lock().unwrap().is_empty(), "на слабую не ушла");
    let paused = env.paused.lock().unwrap().clone();
    assert_eq!(paused[0].0, "t1");
    assert!(paused[0].1.as_deref().unwrap().contains("нет модели не слабее opus"), "{paused:?}");
    assert!(env.backend.notices("a")[0].contains("задача на паузе"));
    assert_eq!(f.snapshot().parked.len(), 1);
    // Классы силы: маршрутные Opus — сильные, прочие — средние, Haiku/Grok/Flash/Cursor — слабые.
    assert!(strength("bothub/claude-opus-5-5") == 2 && strength("gemini-2.5-pro") == 1 && weak.iter().all(|m| strength(m) == 0));
}
