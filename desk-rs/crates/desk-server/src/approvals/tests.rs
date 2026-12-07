use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Extension;
use serde_json::{json, Value};

use super::*;
use crate::app::Remote;
use crate::claude_api::*;
use crate::types::DeskEvent;
use crate::util::Bus;

/// Поддельная сессия: считает ответы, второй ответ на тот же запрос — ошибка, как у desk-claude.
#[derive(Default)]
struct FakeBackend {
    answers: AtomicUsize,
    answered: Mutex<Vec<String>>,
    delay_ms: u64,
    fail: bool,
}

#[async_trait]
impl ClaudeBackend for FakeBackend {
    async fn create_session(&self, _r: CreateSession) -> ClaudeResult<SessionState> {
        Err(ClaudeError::NotImplemented)
    }
    fn session(&self, _id: &str) -> Option<SessionState> {
        None
    }
    fn subscribe(&self, _id: &str) -> ClaudeResult<SessionEvents> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn send(&self, _id: &str, _m: OutgoingMessage) -> ClaudeResult<()> {
        Ok(())
    }
    async fn answer(&self, _id: &str, request_id: &str, _a: PermissionAnswer) -> ClaudeResult<()> {
        tokio::time::sleep(std::time::Duration::from_millis(self.delay_ms)).await;
        if self.fail {
            return Err(ClaudeError::SessionNotFound);
        }
        let mut done = self.answered.lock().unwrap();
        if done.iter().any(|r| r == request_id) {
            return Err(ClaudeError::Failed("Запрос уже обработан".into()));
        }
        done.push(request_id.to_string());
        self.answers.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn interrupt(&self, _id: &str) -> ClaudeResult<()> {
        Ok(())
    }
    async fn set_mode(&self, _id: &str, _m: PermissionMode) -> ClaudeResult<()> {
        Ok(())
    }
    async fn close_session(&self, _id: &str) {}
    async fn close_all(&self) {}
    fn active_sessions(&self, _p: Option<&str>, _t: TaskFilter<'_>) -> Vec<SessionState> {
        vec![]
    }
    async fn load_history(&self, _s: &str, _c: &str) -> ClaudeResult<Vec<ChatItem>> {
        Ok(vec![])
    }
    fn stored_sessions(&self, _p: &str, _t: Option<&str>) -> Vec<StoredSession> {
        vec![]
    }
    fn find_stored_session(&self, _s: &str) -> Option<StoredSession> {
        None
    }
    fn stored_session_count(&self, _p: &str, _t: &str) -> usize {
        0
    }
}

pub fn request(id: &str, tool: &str, what: &str) -> ApprovalRequest {
    ApprovalRequest {
        request_id: id.into(),
        session_id: "s1".into(),
        project_id: "gearsmiths".into(),
        task_key: Some("bug:3".into()),
        session_title: "Gearsmiths · баг".into(),
        tool_name: tool.into(),
        what: what.into(),
        url: "#/p/gearsmiths/t/bug%3A3".into(),
        tag: "perm:s1".into(),
        model: None,
        dangerous: false,
        detail: what.into(),
        ..Default::default()
    }
}

fn registry() -> (Approvals, tokio::sync::broadcast::Receiver<DeskEvent>) {
    let bus = Bus::new();
    let rx = bus.subscribe();
    (Approvals::new(bus), rx)
}

fn drain(rx: &mut tokio::sync::broadcast::Receiver<DeskEvent>) -> Vec<DeskEvent> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[test]
fn new_approval_fields_and_event() {
    let (reg, mut rx) = registry();
    let a = reg.add(Approval::from_request(&request("r1", "Bash", "Bash: git push origin main"), "Gearsmiths".into())).unwrap();
    assert_eq!(a.summary, "git push origin main");
    assert_eq!(a.kind, ApprovalKind::Tool);
    assert_eq!(a.url, "#/p/gearsmiths/t/bug%3A3?session=s1");
    assert_eq!(a.title(), "Gearsmiths: разрешить Bash?");
    assert_eq!(a.body(), "git push origin main\nGearsmiths · баг");
    // Тот же запрос второй раз не добавляется.
    assert!(reg.add(a.clone()).is_none());
    assert_eq!(reg.pending().len(), 1);
    let events = drain(&mut rx);
    assert_eq!(events.len(), 1);
    let v = serde_json::to_value(&events[0]).unwrap();
    assert_eq!(v["type"], "approval-new");
    assert_eq!(v["approval"]["id"], "r1");
    assert_eq!(v["approval"]["state"], "pending");
    assert_eq!(v["approval"]["sessionId"], "s1");
    let q = Approval::from_request(&request("r2", "AskUserQuestion", "вопрос: Какой цвет?"), "M".into());
    assert_eq!((q.kind, q.summary.as_str(), q.title().as_str()), (ApprovalKind::Question, "вопрос: Какой цвет?", "M: Claude спрашивает"));
    // Сессия на модели не от Anthropic: в уведомлении не «Claude».
    let mut gq = request("r4", "AskUserQuestion", "вопрос: Какой цвет?");
    gq.model = Some("cursor/gpt-5".into());
    let gq = Approval::from_request(&gq, "M".into());
    assert_eq!((gq.agent.as_str(), gq.title().as_str()), ("OpenAI · Cursor", "M: OpenAI · Cursor спрашивает"));
    assert_eq!(serde_json::to_value(&gq).unwrap()["agent"], "OpenAI · Cursor");
    let p = Approval::from_request(&request("r3", "ExitPlanMode", "план на одобрение"), "M".into());
    assert_eq!(p.kind, ApprovalKind::Plan);
}

/// Два одновременных решения (ПК и телефон): до сессии доходит ровно одно.
#[tokio::test]
async fn concurrent_decide_reaches_session_once() {
    let (reg, mut rx) = registry();
    let reg = Arc::new(reg);
    reg.add(Approval::from_request(&request("r1", "Bash", "Bash: rm -rf build"), "M".into()));
    let backend = Arc::new(FakeBackend { delay_ms: 30, ..Default::default() });
    let (a, b) = tokio::join!(
        reg.decide(backend.as_ref(), "r1", Decision::Allow.answer(), "pc"),
        reg.decide(backend.as_ref(), "r1", Decision::Deny.answer(), "phone"),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(backend.answers.load(Ordering::SeqCst), 1);
    assert!(a.already != b.already, "{a:?} {b:?}");
    let winner = if a.already { &b } else { &a };
    let loser = if a.already { &a } else { &b };
    assert_eq!(loser.state, winner.state);
    assert_eq!(loser.by, winner.by);
    // Ещё один опоздавший ответ — тоже без эффекта.
    let late = reg.decide(backend.as_ref(), "r1", Decision::Deny.answer(), "ui").await.unwrap();
    assert!(late.already);
    assert_eq!(backend.answers.load(Ordering::SeqCst), 1);
    assert!(reg.pending().is_empty());
    let resolved: Vec<_> = drain(&mut rx).into_iter().filter(|e| matches!(e, DeskEvent::ApprovalResolved { .. })).collect();
    assert_eq!(resolved.len(), 1, "approval-resolved — один раз");
    assert_eq!(reg.decide(backend.as_ref(), "nope", Decision::Allow.answer(), "pc").await, Err(DecideError::NotFound));
}

/// Много параллельных решений на многих потоках.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_parallel_decides() {
    let (reg, _rx) = registry();
    let reg = Arc::new(reg);
    reg.add(Approval::from_request(&request("r1", "Edit", "Edit: /a.rs"), "M".into()));
    let backend = Arc::new(FakeBackend::default());
    let tasks: Vec<_> = (0..16)
        .map(|i| {
            let (reg, backend) = (reg.clone(), backend.clone());
            tokio::spawn(async move { reg.decide(backend.as_ref(), "r1", Decision::Allow.answer(), if i % 2 == 0 { "pc" } else { "phone" }).await.unwrap() })
        })
        .collect();
    let replies = futures::future::join_all(tasks).await;
    assert_eq!(replies.iter().filter(|r| !r.as_ref().unwrap().already).count(), 1);
    assert_eq!(backend.answers.load(Ordering::SeqCst), 1);
}

/// CLI отозвал запрос или сессия закрылась — запрос истекает, кнопки больше ничего не делают.
#[tokio::test]
async fn expires_when_cli_cancels() {
    let (reg, mut rx) = registry();
    reg.add(Approval::from_request(&request("r1", "Bash", "Bash: ls"), "M".into()));
    drain(&mut rx);
    let a = reg.resolved_by_session("r1", PermissionStatus::Cancelled).unwrap();
    assert_eq!((a.state, a.by.as_deref()), (ApprovalState::Expired, None));
    let ev = serde_json::to_value(&drain(&mut rx)[0]).unwrap();
    assert_eq!(ev, json!({"type": "approval-resolved", "id": "r1", "sessionId": "s1", "state": "expired", "by": null, "at": a.decided_at}));
    let backend = FakeBackend::default();
    let r = reg.decide(&backend, "r1", Decision::Allow.answer(), "phone").await.unwrap();
    assert!(r.already);
    assert_eq!(r.state, ApprovalState::Expired);
    assert_eq!(backend.answers.load(Ordering::SeqCst), 0);
    // Сессия уже закрыта, а реестр не знал: ответ не прошёл — запрос тоже истекает.
    reg.add(Approval::from_request(&request("r2", "Bash", "Bash: ls"), "M".into()));
    let gone = FakeBackend { fail: true, ..Default::default() };
    let r = reg.decide(&gone, "r2", Decision::Allow.answer(), "pc").await.unwrap();
    assert!(r.already);
    assert_eq!(r.state, ApprovalState::Expired);
    assert!(reg.pending().is_empty());
}

/// Ответ в чате закрывает уведомление, а кнопка уведомления после этого ничего не делает.
#[tokio::test]
async fn chat_answer_resolves_notification() {
    let (reg, mut rx) = registry();
    reg.add(Approval::from_request(&request("r1", "Bash", "Bash: ls"), "M".into()));
    drain(&mut rx);
    let backend = FakeBackend::default();
    // Через реестр (маршрут карточки в чате)…
    let r = reg.decide(&backend, "r1", Decision::Deny.answer(), "chat").await.unwrap();
    assert_eq!((r.already, r.state, r.by.as_deref()), (false, ApprovalState::Denied, Some("chat")));
    // …событие сессии после этого уже ничего не меняет.
    assert!(reg.resolved_by_session("r1", PermissionStatus::Denied).is_none());
    let events = drain(&mut rx);
    assert_eq!(events.len(), 1);
    let r = reg.decide(&backend, "r1", Decision::Allow.answer(), "phone").await.unwrap();
    assert!(r.already);
    assert_eq!(backend.answers.load(Ordering::SeqCst), 1);
    // Ответ мимо реестра (только событие сессии): вопрос — «отвечено» в чате.
    reg.add(Approval::from_request(&request("q1", "AskUserQuestion", "вопрос: ?"), "M".into()));
    let a = reg.resolved_by_session("q1", PermissionStatus::Allowed).unwrap();
    assert_eq!((a.state, a.by.as_deref()), (ApprovalState::Answered, Some("chat")));
}

#[test]
fn push_payloads() {
    let a = Approval::from_request(&request("r1", "Bash", "Bash: git push"), "Gearsmiths".into());
    let v = push_new_payload(&a);
    assert_eq!(v["type"], "approval");
    assert_eq!(v["tag"], "approval-r1");
    assert_eq!(v["title"], "Gearsmiths: разрешить Bash?");
    assert_eq!(v["body"], "git push\nGearsmiths · баг");
    assert_eq!(v["requireInteraction"], true);
    assert_eq!(v["url"], "#/p/gearsmiths/t/bug%3A3?session=s1");
    assert_eq!(v["actions"], json!([{ "action": "allow", "title": "Разрешить" }, { "action": "deny", "title": "Отклонить" }]));
    let q = Approval::from_request(&request("q1", "AskUserQuestion", "вопрос: ?"), "M".into());
    assert_eq!(push_new_payload(&q)["actions"], json!([{ "action": "open", "title": "Открыть" }]));

    let (reg, _rx) = registry();
    reg.add(a);
    let Claim::Won(done) = reg.claim("r1", ApprovalState::Allowed, "pc") else { panic!() };
    let v = push_resolved_payload(&done);
    assert_eq!(v["type"], "approval-resolved");
    assert_eq!(v["tag"], "approval-r1");
    assert_eq!(v["state"], "allowed");
    assert_eq!(v["by"], "pc");
    assert_eq!(v["title"], "Разрешено на ПК");
    assert!(matches!(reg.claim("r1", ApprovalState::Denied, "phone"), Claim::Already(_)));
}

/// Сервер с поддельной сессией: `remote` — вход для телефона (с проверкой устройства).
async fn serve(remote: bool, backend: Arc<FakeBackend>) -> (String, Arc<crate::desk::Desk>, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[json!({})]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = crate::desk::Desk::new(paths, cfg, Arc::new(env));
    desk.set_claude(backend);
    let app = crate::app::router(desk.clone())
        .layer(axum::middleware::from_fn_with_state(desk.clone(), crate::app::guard))
        .layer(Extension(Remote(remote)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap()
    });
    (format!("http://{addr}"), desk, tmp)
}

/// Вход для телефона: решать могут только привязанные устройства; решение — «на телефоне».
#[tokio::test]
async fn phone_listener_requires_paired_device() {
    let backend = Arc::new(FakeBackend::default());
    let (base, desk, _tmp) = serve(true, backend.clone()).await;
    desk.approvals.add(Approval::from_request(&request("r1", "Bash", "Bash: ls"), "M".into()));
    let http = reqwest::Client::new();
    let url = format!("{base}/api/approvals/r1/decide");
    let body = json!({ "decision": "allow", "by": "pc" });
    // Без cookie устройства — 401, с чужим Origin — 403; сессия ответа не получила.
    let r = http.post(&url).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r = http.post(&url).header("cookie", "desk_device=wrong").json(&body).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let host = base.trim_start_matches("http://").to_string();
    let r = http.get(format!("{base}/api/approvals")).send().await.unwrap();
    assert_eq!(r.status(), 401);
    assert_eq!(backend.answers.load(Ordering::SeqCst), 0);

    let (code, _) = desk.devices.create_pair_code();
    let (_dev, token) = desk.devices.redeem(&code, "телефон", Some("127.0.0.1")).unwrap();
    let cookie = format!("{}={token}", crate::devices::DEVICE_COOKIE);
    let r = http.post(&url).header("cookie", &cookie).header("origin", "http://evil.example").json(&body).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let list: Value = http.get(format!("{base}/api/approvals")).header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["approvals"][0]["id"], "r1");
    assert_eq!(list["settings"], json!({ "pc": "always", "phone": true }));
    // Как service worker: same-origin fetch с cookie и Origin своего адреса.
    let r: Value = http
        .post(&url)
        .header("cookie", &cookie)
        .header("origin", format!("http://{host}"))
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((r["ok"].as_bool(), r["already"].as_bool(), r["state"].as_str(), r["by"].as_str()), (Some(true), Some(false), Some("allowed"), Some("phone")));
    let r: Value = http.post(&url).header("cookie", &cookie).json(&json!({ "decision": "deny" })).send().await.unwrap().json().await.unwrap();
    assert_eq!((r["already"].as_bool(), r["state"].as_str(), r["by"].as_str()), (Some(true), Some("allowed"), Some("phone")));
    assert_eq!(backend.answers.load(Ordering::SeqCst), 1);
    let r = http.post(format!("{base}/api/approvals/none/decide")).header("cookie", &cookie).json(&body).send().await.unwrap();
    assert_eq!(r.status(), 404);
}

/// Окно на ПК и карточка в чате: тот же запрос, кнопка уведомления после ответа в чате — без эффекта.
#[tokio::test]
async fn local_listener_chat_then_notification() {
    let backend = Arc::new(FakeBackend::default());
    let (base, desk, _tmp) = serve(false, backend.clone()).await;
    let base = base.replace("127.0.0.1", "localhost");
    desk.approvals.add(Approval::from_request(&request("r1", "Bash", "Bash: ls"), "M".into()));
    desk.approvals.add(Approval::from_request(&request("q1", "AskUserQuestion", "вопрос: ?"), "M".into()));
    let mut events = desk.bus.subscribe();
    let http = reqwest::Client::new();
    // На вопрос кнопкой уведомления не ответить.
    let r = http.post(format!("{base}/api/approvals/q1/decide")).json(&json!({ "decision": "allow" })).send().await.unwrap();
    assert_eq!(r.status(), 409);
    // Карточка в чате (сессии «нет» у поддельного бэкенда — проверяем сам реестр).
    let reply = answer_from_chat(&desk, "r1", Decision::Deny.answer()).await.unwrap().unwrap();
    assert_eq!((reply.already, reply.state, reply.by.as_deref()), (false, ApprovalState::Denied, Some("chat")));
    let r: Value = http
        .post(format!("{base}/api/approvals/r1/decide"))
        .json(&json!({ "decision": "allow", "by": "pc" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!((r["already"].as_bool(), r["state"].as_str(), r["by"].as_str()), (Some(true), Some("denied"), Some("chat")));
    assert_eq!(backend.answers.load(Ordering::SeqCst), 1);
    let ev = serde_json::to_value(events.recv().await.unwrap()).unwrap();
    assert_eq!((ev["type"].as_str(), ev["id"].as_str(), ev["by"].as_str()), (Some("approval-resolved"), Some("r1"), Some("chat")));
}

/// Контекст для уведомлений: кто, что делает, почему — и наружу (API, push) он не уходит.
#[test]
fn origin_doing_why() {
    let mut r = request("p1", "Bash", "Bash: grep pacman");
    r.task_key = Some("board:t3".into());
    r.input = json!({ "command": "grep pacman /var/log/pacman.log", "description": "Посмотреть\nобновления" });
    r.blocked_path = Some("/var/log/pacman.log".into());
    r.reason = Some("Path is outside allowed working directories".into());
    r.escalated = Some("куратор отдал владельцу: системный журнал".into());
    r.dangerous = true;
    let task = crate::board::store::Task { number: 3, title: " Поле ввода ".into(), status: "review".into(), last_report: Some("отчёт".into()), ..Default::default() };
    let a = Approval::from_request(&r, "S.L.V.S.".into()).with_origin(Some(&task), false);
    assert_eq!(a.origin, "#3 «Поле ввода» · Review");
    assert_eq!(a.doing, "Посмотреть", "описание Bash важнее итога задачи");
    assert_eq!(
        a.why,
        ["опасное действие — решает только владелец", "путь вне папок проекта: /var/log/pacman.log", "Path is outside allowed working directories", "куратор отдал владельцу: системный журнал"]
    );
    let v = serde_json::to_value(&a).unwrap();
    assert!(v.get("input").is_none() && v.get("why").is_none() && v.get("origin").is_none(), "{v}");
    // Без описания — последний итог задачи; сессия куратора — «куратор».
    let b = Approval::from_request(&request("p2", "Edit", "Edit: /x"), "S".into()).with_origin(Some(&task), false);
    assert_eq!(b.doing, "отчёт");
    assert_eq!(Approval::from_request(&request("p3", "Edit", "Edit: /x"), "S".into()).with_origin(None, true).origin, "куратор");
}

#[test]
fn clip_words_keeps_words() {
    // Запрос #3: раньше «… cd /home/u/project-d», теперь — по слову.
    let cmd = r#"grep -E "upgraded (webkit2gtk-4.1|gtk3|mesa|libwpe|wpebackend)" /var/log/pacman.log | tail -6; cd /home/u/project-desk/.slvs/worktrees/x && git log"#;
    assert_eq!(clip_words(cmd, 120), r#"grep -E "upgraded (webkit2gtk-4.1|gtk3|mesa|libwpe|wpebackend)" /var/log/pacman.log | tail -6; cd…"#);
    // Одно длинное слово без пробелов рядом — режется с «…».
    assert_eq!(clip_words("cd /home/u/project-desk && ls", 20), "cd /home/u/project-d…");
    assert_eq!(clip_words("один два три четыре пять", 17), "один два три…");
    assert_eq!(clip_words("коротко", 20), "коротко");
    let body = Approval::from_request(&request("p4", "Bash", &format!("Bash: {}", "слово ".repeat(80))), "S".into()).body();
    assert!(body.starts_with("слово") && body.contains("слово…\n"), "{body}");
}

/// Передача куратором в «Нужны решения»: команда целиком, зачем и причина куратора.
#[test]
fn permit_question_text() {
    let mut r = request("p5", "Bash", "Bash: curl …");
    r.detail = "curl -sfLO http://archive.ubuntu.com/x.deb && bsdtar -xf x.deb".into();
    r.input = json!({ "command": r.detail, "description": "Скачать libbacktrace" });
    r.escalated = Some("куратор отдал владельцу: качает из сети".into());
    assert_eq!(
        crate::board::decisions::permit_text(&r),
        "Делает: Скачать libbacktrace\ncurl -sfLO http://archive.ubuntu.com/x.deb && bsdtar -xf x.deb\nПочему у вас: куратор отдал владельцу: качает из сети"
    );
}

#[test]
fn config() {
    assert_eq!(ApprovalsConfig::from_config(&Value::Null), ApprovalsConfig { pc: PcMode::Always, phone: true });
    assert_eq!(
        ApprovalsConfig::from_config(&json!({"pc": "when_hidden", "phone": "off"})),
        ApprovalsConfig { pc: PcMode::WhenHidden, phone: false }
    );
    assert_eq!(ApprovalsConfig::from_config(&json!({"pc": "off", "phone": true})).pc, PcMode::Off);
    assert_eq!(ApprovalsConfig::from_config(&json!({"pc": "мусор"})).pc, PcMode::Always);
}
