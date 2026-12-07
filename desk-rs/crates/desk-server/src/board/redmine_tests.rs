//! Доска проекта с Redmine (несколько репозиториев, git `ask`): задачи владельца, куратора и чатов задач
//! Redmine попадают на неё и видны в `GET /api/p/main/board`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::tests::{env_conf, Env};
use crate::projects::MAIN_PROJECT;

/// Панель с доской задач Redmine из двух git-репозиториев (`redmineBoard.agtx.repos`).
fn redmine_env() -> (Env, tempfile::TempDir) {
    let repos = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for name in ["acme-api", "acme-web"] {
        let r = repos.path().join(name);
        std::fs::create_dir_all(&r).unwrap();
        let st = desk_claude::command::std_command("git").current_dir(&r).args(["init", "-q", "-b", "main"]).status().unwrap();
        assert!(st.success());
        paths.push(r.to_string_lossy().into_owned());
    }
    let e = env_conf("ask", 3, json!({}), json!({}), json!({}), json!({ (crate::ext::BOARD_KEY): { "agtx": { "repos": paths } } }));
    assert!(super::native(&e.desk.config(), MAIN_PROJECT), "у Main своя доска");
    (e, repos)
}

async fn serve(d: &Arc<crate::Desk>) -> String {
    let app = crate::app::router(d.clone())
        .layer(axum::middleware::from_fn_with_state(d.clone(), crate::app::guard))
        .layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://localhost:{}", addr.port())
}

/// Токен из `--mcp-config` сессии (сервер `slvs`).
fn token_of(config_file: &str) -> String {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(config_file).unwrap()).unwrap();
    v["mcpServers"]["slvs"]["headers"]["Authorization"].as_str().unwrap().trim_start_matches("Bearer ").to_string()
}

async fn rpc(http: &reqwest::Client, base: &str, token: &str, method: &str, params: Value) -> Value {
    http.post(format!("{base}/mcp/board"))
        .bearer_auth(token)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redmine_project_tasks_from_owner_curator_and_chat_land_on_board() {
    let (e, _repos) = redmine_env();
    let d = e.desk.clone();
    let base = serve(&d).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();

    // Владелец: «Новая задача» на доске.
    let r = http
        .post(format!("{base}/api/p/{MAIN_PROJECT}/board/tasks"))
        .header("origin", "http://localhost:5173")
        .json(&json!({ "title": "от владельца", "repo": "acme-web" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    // Неизвестный репозиторий — понятная ошибка, а не пропавшая задача.
    let r = http.post(format!("{base}/api/p/{MAIN_PROJECT}/board/tasks")).header("origin", "http://localhost:5173").json(&json!({ "title": "x", "repo": "nope" })).send().await.unwrap();
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("acme-api, acme-web"));

    // Куратор проекта: его сессия с MCP доски, create_task по HTTP.
    let r = http.post(format!("{base}/api/claude/sessions")).header("origin", "http://localhost:5173").json(&json!({ "projectId": MAIN_PROJECT })).send().await.unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let cur = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(cur.coordinator && cur.setup.append.contains(&format!("You are the curator of project {}", crate::ext::MAIN_PROJECT_NAME)));
    assert!(!cur.setup.append.contains(super::prompts::CHAT_BOARD_PREFIX), "строка чата — не куратору");
    let file = cur.setup.mcp_configs.iter().find(|f| f.ends_with(&format!("{MAIN_PROJECT}-curator.json"))).expect("MCP доски у куратора").clone();
    let r = rpc(&http, &base, &token_of(&file), "tools/call", json!({ "name": "create_task", "arguments": { "title": "от куратора", "repo": "acme-api" } })).await;
    assert_eq!(r["result"]["isError"], false, "{r}");

    // Чат задачи Redmine (обычный чат проекта): видит доску и заводит задачу в Backlog.
    let setup = crate::app::session_setup(&d, MAIN_PROJECT).unwrap();
    assert!(setup.append.contains(super::prompts::CHAT_BOARD_PREFIX), "{}", setup.append);
    assert!(setup.append.contains("Isolation:"), "строка изоляции на месте: {}", setup.append);
    assert!(!setup.append.contains("agtx (create_task)") && !setup.append.contains("project_id этого проекта"), "{}", setup.append);
    assert!(setup.allowed_tools.iter().any(|t| t == "mcp__slvs__create_task"));
    let chat = token_of(setup.mcp_configs.iter().find(|f| f.ends_with(&format!("{MAIN_PROJECT}-chat.json"))).unwrap());
    let r = rpc(&http, &base, &chat, "tools/list", json!({})).await;
    let names: Vec<&str> = r["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"create_task") && names.contains(&"list_tasks") && names.contains(&"move_task") && names.contains(&"create_task_note"), "{names:?}");
    assert!(!names.contains(&"delete_task"), "{names:?}");
    let r = rpc(&http, &base, &chat, "tools/call", json!({ "name": "create_task", "arguments": { "title": "из чата Redmine", "repo": "acme-web", "start": "planning" } })).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    // Ошибка видна модели (isError с причиной), а не теряется.
    let r = rpc(&http, &base, &chat, "tools/call", json!({ "name": "create_task", "arguments": { "title": "в никуда", "repo": "nope" } })).await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("Нет репозитория nope"), "{r}");
    // Удалять задачи чат не может (двигает — как кнопки, `actions_tests`).
    let r = rpc(&http, &base, &chat, "tools/call", json!({ "name": "delete_task", "arguments": { "task_id": "1" } })).await;
    assert_eq!(r["result"]["isError"], true, "{r}");

    // Всё — на доске проекта, у каждой задачи свой репозиторий; из чата — не запущена.
    let board: Value = http.get(format!("{base}/api/p/{MAIN_PROJECT}/board")).send().await.unwrap().json().await.unwrap();
    let tasks = board["tasks"].as_array().unwrap();
    let find = |title: &str| tasks.iter().find(|t| t["title"] == title).unwrap_or_else(|| panic!("нет «{title}» на доске: {board}"));
    assert_eq!(find("от владельца")["repo"], "acme-web");
    assert_eq!(find("от куратора")["repo"], "acme-api");
    let from_chat = find("из чата Redmine");
    assert_eq!((from_chat["repo"].as_str(), from_chat["status"].as_str(), from_chat["source"].as_str()), (Some("acme-web"), Some("backlog"), Some("chat")));
    assert_eq!(tasks.len(), 3, "{board}");
    assert_eq!(board["gitPolicy"], "ask", "вливает владелец");
    let id = from_chat["id"].as_str().unwrap();
    assert_eq!(board["cards"][id]["repo"], "acme-web");
    // Куратор узнал о задаче из чата.
    assert!(d.board.get(MAIN_PROJECT).curator.inbox.iter().any(|n| n.text.contains("из чата")) || e.fake.notices.lock().unwrap().iter().any(|(_, t)| t.contains("из чата")));
}

/// Обычный чат проекта без своей доски: инструментов доски нет, вызов — понятная ошибка.
#[tokio::test]
async fn chat_board_tools_only_with_native_board() {
    let e = env_conf("ask", 3, json!({}), json!({}), json!({}), json!({}));
    let d = e.desk.clone();
    assert!(!super::native(&d.config(), MAIN_PROJECT), "без репозиториев у Main доски нет");
    let names: Vec<String> = super::mcp::chat_tools(&d, MAIN_PROJECT).iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    assert!(!names.iter().any(|n| n == "create_task"), "{names:?}");
    assert!(names.iter().any(|n| n == "create_task_note"), "заметка Redmine — и без доски: {names:?}");
    let chat = super::Caller { project: MAIN_PROJECT.into(), role: super::Role::Chat, chat: None };
    let err = super::mcp::call(&d, &chat, "create_task", &json!({ "title": "x" })).await.unwrap_err();
    assert!(format!("{err:#}").contains("нет репозиториев"), "{err:#}");
    // У проекта со своей доской — есть.
    assert!(super::mcp::chat_tools(&d, "mega").iter().any(|t| t["name"] == "create_task"));
}

/// Жалоба владельца: «пишу в чат куратора Main — чат не реагирует, а под капотом что-то идёт».
/// Сессия куратора закрылась (процесс CLI вышел), панель ещё показывает её ленту; сообщение
/// владельца поднимает куратора с тем же разговором (`--resume`), уходит в новую сессию, и панель
/// узнаёт её id — в ответе на отправку, событием `curator-session` и в списке чатов. То же — когда
/// менеджер уже забыл закрытую сессию и когда сообщение начинает новую часть разговора.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_message_to_closed_main_curator_reaches_live_curator() {
    use crate::claude_api::{ClaudeBackend, SessionStatus};
    use crate::types::DeskEvent;
    let (e, _repos) = redmine_env();
    let d = e.desk.clone();
    let base = serve(&d).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let post = |path: String, body: Value| {
        let (http, base) = (http.clone(), base.clone());
        async move {
            let r = http.post(format!("{base}{path}")).header("origin", "http://localhost:5173").json(&body).send().await.unwrap();
            let status = r.status();
            let v: Value = r.json().await.unwrap_or(Value::Null);
            assert_eq!(status, 200, "{path}: {v}");
            v
        }
    };
    let slots = || {
        let (http, base) = (http.clone(), base.clone());
        async move { http.get(format!("{base}/api/claude/sessions?project={MAIN_PROJECT}&task=none")).send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let switched_to = |rx: &mut tokio::sync::broadcast::Receiver<DeskEvent>| {
        let mut to = None;
        while let Ok(ev) = rx.try_recv() {
            if let DeskEvent::CuratorSession { project, session_id, previous } = ev {
                assert_eq!(project, MAIN_PROJECT);
                to = Some((session_id, previous));
            }
        }
        to
    };

    let cur = post(format!("/api/p/{MAIN_PROJECT}/board/curator"), json!({})).await;
    let old = cur["id"].as_str().unwrap().to_string();
    let old_sdk = cur["sdkSessionId"].as_str().unwrap().to_string();
    assert_eq!(slots().await["board"]["curator"]["sessionId"], old.as_str());

    // 1. Процесс CLI куратора вышел: сессия «Закрыта», лента ещё в панели.
    e.fake.set_status(&old, SessionStatus::Closed);
    let mut rx = d.bus.subscribe();
    let r = post(format!("/api/claude/sessions/{old}/message"), json!({ "text": "Что с задачей 12346?" })).await;
    let new = r["sessionId"].as_str().expect("ответ называет сессию, куда ушло сообщение").to_string();
    assert_ne!(new, old, "сообщение не в закрытую сессию");
    assert!(e.fake.sent_to(&old).is_empty(), "{:?}", e.fake.sent_to(&old));
    assert!(e.fake.sent_to(&new).iter().any(|t| t.ends_with("Что с задачей 12346?")), "{:?}", e.fake.sent_to(&new));
    let created = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(created.coordinator && created.title.starts_with("Куратор"));
    assert_eq!(created.resume.as_deref(), Some(old_sdk.as_str()), "тот же разговор: --resume");
    assert_eq!(switched_to(&mut rx), Some((new.clone(), Some(old.clone()))), "событие для панели: перейти на новую сессию");
    assert_eq!(slots().await["board"]["curator"]["sessionId"], new.as_str(), "список чатов — живой куратор");
    // Куратор ответил — ответ в новой сессии, которую панель теперь показывает.
    e.fake.finish_turn(&new, "По 12346 PR на ревью");
    assert_eq!(e.fake.session(&new).unwrap().status, SessionStatus::Idle);

    // 2. Сессию закрыли совсем (менеджер её забыл): сообщение в её id — тоже живому куратору.
    e.fake.close_session(&new).await;
    e.fake.sessions.lock().unwrap().retain(|s| s.id != new);
    let r = post(format!("/api/claude/sessions/{new}/message"), json!({ "text": "и ещё вопрос" })).await;
    let third = r["sessionId"].as_str().unwrap().to_string();
    assert!(third != new && third != old);
    assert!(e.fake.sent_to(&third).iter().any(|t| t.ends_with("и ещё вопрос")));
    assert_eq!(switched_to(&mut rx).map(|x| x.0), Some(third.clone()));

    // 3. Живой куратор, сообщение начинает новую тему (план выполнен): чат тот же, контекст
    //    очищается командой /clear, новой сессии нет.
    let _ = super::context::TOPIC_HOOK.set(super::memory_tests::topic_hook);
    let caller = super::Caller { project: MAIN_PROJECT.into(), role: super::Role::Curator, chat: None };
    super::mcp::call(&d, &caller, "plan_set", &json!({ "steps": ["Разобрать жалобу на ветки релиза"] })).await.unwrap();
    super::mcp::call(&d, &caller, "plan_step", &json!({ "id": 1, "status": "done" })).await.unwrap();
    e.fake.set_context(&third, 40_000);
    let r = post(format!("/api/claude/sessions/{third}/message"), json!({ "text": "НОВАЯ ТЕМА: теперь займись отчётом по продажам" })).await;
    assert_eq!(r["sessionId"].as_str(), Some(third.as_str()), "чат один");
    for _ in 0..200 {
        if e.fake.sent_to(&third).last().is_some_and(|t| t.ends_with("НОВАЯ ТЕМА: теперь займись отчётом по продажам")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let sent = e.fake.sent_to(&third);
    assert!(sent.iter().any(|t| t == "/clear"), "{sent:?}");
    assert!(sent.last().unwrap().ends_with("НОВАЯ ТЕМА: теперь займись отчётом по продажам"), "{sent:?}");
    assert_eq!(e.fake.session(&third).unwrap().status, SessionStatus::Idle);
    assert_eq!(slots().await["board"]["curator"]["sessionId"], third.as_str());

    // Обычный закрытый чат (не куратор) по-прежнему не поднимается сам.
    let r = http.post(format!("{base}/api/claude/sessions/nope/message")).header("origin", "http://localhost:5173").json(&json!({ "text": "x" })).send().await.unwrap();
    assert_eq!(r.status(), 500);
    assert_eq!(e.fake.created.lock().unwrap().len(), 3, "лишнего куратора нет");
}

/// То же с настоящим менеджером сессий и поддельным `claude`: сессию куратора закрыли, владелец
/// пишет в её чат — куратор поднимается с `--resume`, сообщение доходит, ответ — в новой сессии.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_curator_answers_with_real_cli() {
    use crate::claude_api::{ChatItem, SessionEvent};
    let exe = std::env::current_exe().unwrap();
    let Some(fake) = exe.parent().and_then(|d| d.parent()).map(|d| d.join("fake-claude")).filter(|p| p.exists()) else {
        eprintln!("fake-claude не собран (cargo test --workspace) — пропуск");
        return;
    };
    let repos = tempfile::tempdir().unwrap();
    let r = repos.path().join("acme-api");
    std::fs::create_dir_all(&r).unwrap();
    assert!(desk_claude::command::std_command("git").current_dir(&r).args(["init", "-q", "-b", "main"]).status().unwrap().success());
    let e = env_conf("ask", 3, json!({ "executable": fake }), json!({}), json!({}), json!({ (crate::ext::BOARD_KEY): { "agtx": { "repos": [r] } } }));
    let backend = crate::claude_backend::DeskClaudeBackend::new(e.desk.paths.data_dir.clone(), e.desk.host(), Default::default());
    e.desk.set_claude(backend);
    let d = e.desk.clone();
    let base = serve(&d).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap();
    let wait = |sid: String, what: &'static str| {
        let d = d.clone();
        async move {
            for _ in 0..100 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Ok(mut rx) = d.claude().subscribe(&sid) else { continue };
                if let Some(SessionEvent::Snapshot { items, .. }) = rx.recv().await {
                    if items.iter().any(|i| matches!(i, ChatItem::Assistant { text, .. } if text.contains(what))) {
                        return true;
                    }
                }
            }
            false
        }
    };

    let cur = super::session::ensure_curator(&d, MAIN_PROJECT, None).await.unwrap();
    let send = |sid: &str, text: &str| {
        let url = format!("{base}/api/claude/sessions/{sid}/message");
        let req = http.post(url).header("origin", "http://localhost:5173").json(&json!({ "text": text }));
        let text = text.to_string();
        async move {
            let r = req.send().await.unwrap();
            let status = r.status();
            let v = r.json::<Value>().await.unwrap_or(Value::Null);
            assert_eq!(status, 200, "{text}: {v}");
            v
        }
    };
    let r = send(&cur.id, "первый вопрос").await;
    assert_eq!(r["sessionId"], cur.id.as_str());
    assert!(wait(cur.id.clone(), "echo: ").await, "куратор не ответил");
    let sdk = d.claude().session(&cur.id).and_then(|s| s.sdk_session_id).expect("id разговора");
    // Сессию куратора закрыли (процесс CLI остановлен, менеджер её забыл); лента ещё в панели.
    d.claude().close_session(&cur.id).await;
    assert!(d.claude().session(&cur.id).is_none());
    let r = send(&cur.id, "ты тут?").await;
    let new = r["sessionId"].as_str().unwrap().to_string();
    assert_ne!(new, cur.id);
    assert!(wait(new.clone(), "ты тут?").await, "ответа в новой сессии нет");
    // fake-claude продолжает разговор с id из `--resume`: тот же разговор.
    assert_eq!(d.claude().session(&new).and_then(|s| s.sdk_session_id), Some(sdk));
    assert_eq!(d.board.get(MAIN_PROJECT).curator.session_id.as_deref(), Some(new.as_str()));
    d.claude().close_all().await;
}
