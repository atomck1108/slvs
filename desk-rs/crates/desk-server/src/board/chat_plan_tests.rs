//! План обычного чата («ассистента», `chat_plan.rs`): чат задачи Redmine у проекта без своей доски
//! и чат задачи проекта со своей доской — инструменты `plan_*`, блок плана в начале хода, правки
//! и ответы владельца через маршруты, один план на задачу между сессиями.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::memory::{self, Agent, PLAN_OPEN};
use super::tests::{env_conf, Env};
use super::{chat_plan, Caller, Role};
use crate::claude_api::CreateSession;
use crate::projects::MAIN_PROJECT;

async fn serve(d: &Arc<crate::Desk>) -> String {
    let app = crate::app::router(d.clone())
        .layer(axum::middleware::from_fn_with_state(d.clone(), crate::app::guard))
        .layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://localhost:{}", addr.port())
}

fn token_of(config_file: &str) -> String {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(config_file).unwrap()).unwrap();
    v["mcpServers"]["slvs"]["headers"]["Authorization"].as_str().unwrap().trim_start_matches("Bearer ").to_string()
}

struct Web {
    http: reqwest::Client,
    base: String,
}

impl Web {
    async fn new(d: &Arc<crate::Desk>) -> Web {
        Web { http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap(), base: serve(d).await }
    }
    async fn post(&self, path: &str, body: Value) -> Value {
        let r = self.http.post(format!("{}{path}", self.base)).header("origin", "http://localhost:5173").json(&body).send().await.unwrap();
        let status = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        assert_eq!(status, 200, "{path}: {v}");
        v
    }
    async fn get(&self, path: &str) -> Value {
        let r = self.http.get(format!("{}{path}", self.base)).send().await.unwrap();
        assert_eq!(r.status(), 200, "{path}");
        r.json().await.unwrap()
    }
    async fn rpc(&self, token: &str, method: &str, params: Value) -> Value {
        self.http
            .post(format!("{}/mcp/board", self.base))
            .bearer_auth(token)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

/// Сессия обычного чата так, как её заводит `POST /api/claude/sessions`: настройка проекта и план чата.
async fn chat_session(e: &Env, pid: &str, key: Option<&str>) -> (crate::claude_api::SessionState, String) {
    let d = &e.desk;
    let mut setup = crate::app::session_setup(d, pid).unwrap();
    chat_plan::apply(d, pid, key, &mut setup);
    let file = setup.mcp_configs.iter().find(|f| f.contains("-chat-")).cloned().expect("MCP slvs с ключом чата");
    let s = d
        .claude()
        .create_session(CreateSession {
            project_id: pid.into(),
            task_key: key.map(String::from),
            coordinator: false,
            title: format!("#{}", key.unwrap_or("чат")),
            resume: None,
            permission_mode: None,
            model: None,
            history: vec![],
            setup,
            launch: crate::app::launch(d, pid).unwrap(),
        })
        .await
        .unwrap();
    (s, token_of(&file))
}

fn last_sent(e: &Env, sid: &str) -> String {
    e.fake.sent_to(sid).last().cloned().unwrap_or_default()
}

#[test]
fn chat_key_of_session_kinds() {
    assert_eq!(chat_plan::key_of(false, None).as_deref(), Some("general"));
    assert_eq!(chat_plan::key_of(true, None), None, "чат проекта своей доски — куратор");
    assert_eq!(chat_plan::key_of(false, Some("12346")).as_deref(), Some("12346"));
    assert_eq!(chat_plan::key_of(true, Some("issue:12")).as_deref(), Some("issue:12"));
    for k in ["board:aa", "quality-review:aa", "llm-once:1"] {
        assert_eq!(chat_plan::key_of(true, Some(k)), None, "{k}");
    }
    assert_eq!(memory::agent_param(None, Some("12346")), Agent::Chat("12346".into()));
    assert_eq!(memory::agent_param(Some("t1"), Some("12346")), Agent::Task("t1".into()));
    assert_eq!(memory::agent_param(None, Some(" ")), Agent::Curator);
}

/// Чат задачи Redmine у Bothub без своей доски: план — инструментами чата, в начале каждого хода,
/// правки и ответы владельца — через маршруты, новая сессия той же задачи — тот же план.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redmine_chat_keeps_plan_like_curator() {
    let e = env_conf("ask", 3, json!({}), json!({}), json!({}), json!({}));
    let d = e.desk.clone();
    assert!(!super::native(&d.config(), MAIN_PROJECT), "план чата не зависит от своей доски");
    *e.fake.list_active.lock().unwrap() = true;
    let web = Web::new(&d).await;

    let (s, token) = chat_session(&e, MAIN_PROJECT, Some("12346")).await;
    let created = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(created.setup.append.contains(chat_plan::PROMPT_LINE), "{}", created.setup.append);
    assert!(created.setup.allowed_tools.iter().any(|t| t == "mcp__slvs__plan_set"));
    assert!(!created.setup.mcp_configs.iter().any(|f| f.ends_with("bothub-chat.json")), "токен проекта заменён токеном чата");
    assert_eq!(Agent::of(&d, &s), Some(Agent::Chat("12346".into())));

    // Инструменты плана у чата есть, и запись идёт в план этой задачи.
    let r = web.rpc(&token, "tools/list", json!({})).await;
    let names: Vec<&str> = r["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    for n in ["plan_set", "plan_update", "plan_step", "plan_insert", "get_state", "update_state", "create_task_note"] {
        assert!(names.contains(&n), "{n}: {names:?}");
    }
    let r = web
        .rpc(&token, "tools/call", json!({ "name": "plan_set", "arguments": { "goal": "Отчёты снова выгружаются", "steps": ["Разобрать падение выгрузки отчётов", "Починить выгрузку отчётов в Excel"] } }))
        .await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let agent = Agent::Chat("12346".into());
    let plan = d.board.memory.get(MAIN_PROJECT, &agent).plan;
    assert_eq!((plan.steps.len(), plan.updated_by.as_deref()), (2, Some("chat")));
    assert!(d.paths.data_dir.join(format!("projects/{MAIN_PROJECT}/chats/12346/memory.json")).exists(), "план на диске рядом с планами доски");
    assert!(e.fake.notices.lock().unwrap().iter().any(|(sid, t)| sid == &s.id && t.contains("план записан заново")), "заметка в ленту чата");

    // Ход чата начинается с плана.
    web.post(&format!("/api/claude/sessions/{}/message", s.id), json!({ "text": "Как дела?" })).await;
    let sent = last_sent(&e, &s.id);
    assert!(sent.starts_with(PLAN_OPEN) && sent.contains("Починить выгрузку отчётов в Excel") && sent.ends_with("Как дела?"), "{sent}");

    // Владелец правит план кнопками: убрал второй пункт, поменял цель — следующий ход видит правку.
    let v = web.get(&format!("/api/p/{MAIN_PROJECT}/board/memory?chat=12346")).await;
    assert_eq!(v["cap"], memory::CHAT_CAP);
    let mut p = v["plan"].clone();
    p["goal"] = json!("Только разобраться");
    p["steps"].as_array_mut().unwrap().truncate(1);
    let v = web.post(&format!("/api/p/{MAIN_PROJECT}/board/memory"), json!({ "chat": "12346", "plan": p, "state": "## Решения\nExcel не трогаем" })).await;
    assert_eq!(v["plan"]["steps"].as_array().unwrap().len(), 1, "{v}");
    assert!(e.fake.notices.lock().unwrap().iter().any(|(sid, t)| sid == &s.id && t.contains("владелец изменил план")));
    web.post(&format!("/api/claude/sessions/{}/message", s.id), json!({ "text": "дальше" })).await;
    let sent = last_sent(&e, &s.id);
    assert!(sent.contains("Только разобраться") && !sent.contains("в Excel"), "{sent}");
    assert!(d.board.memory.state(MAIN_PROJECT, &agent).contains("Excel не трогаем"));

    // Вопрос владельцу по пункту → ответ кнопкой: в пункт и сообщением в свободный чат.
    let r = web.rpc(&token, "tools/call", json!({ "name": "plan_update", "arguments": { "id": 1, "status": "waiting", "question": "Какой формат нужен?" } })).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let v = web.get(&format!("/api/p/{MAIN_PROJECT}/board/memory?chat=12346")).await;
    assert_eq!(v["questions"][0]["question"], "Какой формат нужен?", "{v}");
    web.post(&format!("/api/p/{MAIN_PROJECT}/board/memory/answer"), json!({ "chat": "12346", "item": 1, "text": "xlsx" })).await;
    let sent = last_sent(&e, &s.id);
    assert!(sent.contains("owner's answer to the question on item [1]") && sent.contains("answer received: «xlsx»"), "{sent}");
    assert_eq!(d.board.memory.get(MAIN_PROJECT, &agent).plan.steps[0].answer.as_deref(), Some("xlsx"));

    // Новая сессия той же задачи — тот же план; другая задача — свой (пустой).
    let (s2, token2) = chat_session(&e, MAIN_PROJECT, Some("12346")).await;
    assert_eq!(token2, token, "один токен на задачу");
    web.post(&format!("/api/claude/sessions/{}/message", s2.id), json!({ "text": "продолжим" })).await;
    assert!(last_sent(&e, &s2.id).contains("Разобрать падение выгрузки отчётов"), "{}", last_sent(&e, &s2.id));
    let (s3, token3) = chat_session(&e, MAIN_PROJECT, Some("12347")).await;
    assert_ne!(token3, token);
    web.post(&format!("/api/claude/sessions/{}/message", s3.id), json!({ "text": "привет" })).await;
    let sent = last_sent(&e, &s3.id);
    assert!(sent.starts_with(PLAN_OPEN) && sent.contains("No open items") && !sent.contains("выгрузки"), "{sent}");
    web.rpc(&token3, "tools/call", json!({ "name": "plan_insert", "arguments": { "text": "Ответить клиенту про сроки релиза" } })).await;
    assert_eq!(d.board.memory.get(MAIN_PROJECT, &Agent::Chat("12347".into())).plan.steps.len(), 1);
    assert_eq!(d.board.memory.get(MAIN_PROJECT, &agent).plan.steps.len(), 1, "планы задач раздельны");
    assert!(d.board.memory.get(MAIN_PROJECT, &agent).plan.steps.iter().all(|s| !s.text.contains("сроки")));
}

/// Чат задачи проекта со своей доской: свой план чата, куратор и агенты задач — отдельно; токен
/// проекта без ключа (старые сессии) инструментов плана не получает.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_task_chat_has_own_plan_beside_curator() {
    let e = super::tests::env_with("ask", 3);
    let d = e.desk.clone();
    assert!(super::native(&d.config(), "mega"));
    let web = Web::new(&d).await;
    let (s, token) = chat_session(&e, "mega", Some("issue:12")).await;
    assert_eq!(Agent::of(&d, &s), Some(Agent::Chat("issue:12".into())));
    let r = web.rpc(&token, "tools/call", json!({ "name": "plan_insert", "arguments": { "text": "Разобрать жалобу из issue про вход" } })).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert!(d.board.memory.get("mega", &Agent::Curator).plan.is_empty(), "план куратора не тронут");
    assert_eq!(d.board.memory.get("mega", &Agent::Chat("issue:12".into())).plan.steps.len(), 1);
    // Текстом «убери пункт» модель снимает пункт теми же инструментами.
    let r = web.rpc(&token, "tools/call", json!({ "name": "plan_step", "arguments": { "id": 1, "status": "dropped" } })).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert!(d.board.memory.get("mega", &Agent::Chat("issue:12".into())).plan.active().is_empty());

    let old = Caller { project: "mega".into(), role: Role::Chat, chat: None };
    assert!(super::mcp::call(&d, &old, "plan_get", &json!({})).await.is_err());
    let names: Vec<String> = super::mcp::handle(&d, &old, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap()["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();
    assert!(!names.iter().any(|n| n == "plan_set"), "{names:?}");
}
