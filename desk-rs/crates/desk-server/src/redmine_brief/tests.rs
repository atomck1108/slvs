//! Задача Redmine доходит до агента по всем путям: чат задачи (новый, `--resume`, новый разговор
//! после «слишком большого» запроса, перезапуск с новыми MCP), агент задачи доски, инструмент
//! `redmine_issue`; не загрузилась — агенту причина, владельцу заметка. Redmine — подменный HTTP-сервер.

use std::sync::{Arc, Mutex};

use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::IntoResponse;
use serde_json::{json, Value};

use super::*;
use crate::board::tests::{env_conf, Env};
use crate::claude_api::SessionState;
use crate::projects::MAIN_PROJECT;

const KEY: &str = "k-secret-redmine-key";
const ID: i64 = 12345;

/// Подменный Redmine: `ok` — отвечает задачей, иначе 500 на всё; ключ проверяется.
#[derive(Clone)]
struct FakeRedmine {
    ok: Arc<Mutex<bool>>,
    description: Arc<Mutex<String>>,
    hits: Arc<Mutex<Vec<String>>>,
}

fn raw_issue(description: &str) -> Value {
    json!({
        "id": ID, "project": { "id": 1, "name": "Acme" }, "tracker": { "id": 2, "name": "Фича" },
        "status": { "id": 2, "name": "В работе", "is_closed": false }, "priority": { "id": 3, "name": "Нормальный" },
        "author": { "id": 4, "name": "Аня" }, "assigned_to": { "id": 5, "name": "Боря" },
        "subject": "Кнопка оплаты", "description": description,
        "custom_fields": [{ "id": 7, "name": "Вектор", "value": "Billing" }],
        "created_on": "2026-11-01T10:00:00Z", "updated_on": "2026-11-10T10:00:00Z",
        "journals": [
            { "id": 1, "user": { "id": 4, "name": "Аня" }, "notes": "Уточнение: кнопка синяя.", "created_on": "2026-11-02T10:00:00Z", "details": [] },
            { "id": 2, "user": { "id": 5, "name": "Боря" }, "notes": "", "created_on": "2026-11-03T10:00:00Z",
              "details": [{ "property": "attr", "name": "status_id", "old_value": "1", "new_value": "2" }] }
        ],
        "attachments": [{ "id": 31, "filename": "макет.png", "filesize": 3, "content_type": "image/png",
            "content_url": "http://placeholder/attachments/download/31/m.png", "author": { "id": 4, "name": "Аня" }, "created_on": "2026-11-01T10:00:00Z" }]
    })
}

impl FakeRedmine {
    async fn start(description: &str) -> (FakeRedmine, String) {
        let f = FakeRedmine { ok: Arc::new(Mutex::new(true)), description: Arc::new(Mutex::new(description.into())), hits: Arc::default() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let st = f.clone();
        let b = base.clone();
        let app = axum::Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
            let st = st.clone();
            let b = b.clone();
            async move {
                st.hits.lock().unwrap().push(uri.path().to_string());
                if headers.get("x-redmine-api-key").and_then(|v| v.to_str().ok()) != Some(KEY) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                if !*st.ok.lock().unwrap() {
                    return (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response();
                }
                let mut issue = raw_issue(&st.description.lock().unwrap());
                issue["attachments"][0]["content_url"] = json!(format!("{b}/attachments/download/31/m.png"));
                match uri.path() {
                    "/issue_statuses.json" => axum::Json(json!({ "issue_statuses": [{ "id": 1, "name": "Новая" }, { "id": 2, "name": "В работе" }] })).into_response(),
                    "/issues.json" => axum::Json(json!({ "issues": [issue], "total_count": 1 })).into_response(),
                    p if p == format!("/issues/{ID}.json") => axum::Json(json!({ "issue": issue })).into_response(),
                    "/attachments/31.json" => axum::Json(json!({ "attachment": issue["attachments"][0] })).into_response(),
                    "/attachments/download/31/m.png" => (StatusCode::OK, "PNG").into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (f, base)
    }
    fn set_ok(&self, ok: bool) {
        *self.ok.lock().unwrap() = ok;
    }
}

/// Панель: главный проект (Redmine, без своей доски) и Mega; `mega_redmine` — у Mega Redmine и своя доска.
/// У Mega — свой Redmine (`Desk::redmine_for`): адрес в проекте, ключ — как со страницы настроек.
fn env(base: &str, mega_redmine: bool) -> Env {
    let mega = if mega_redmine { json!({ "redmine": { "url": base } }) } else { json!({}) };
    let e = env_conf("ask", 3, json!({}), mega, json!({}), json!({ "redmineUrl": base, "redmineApiKey": KEY }));
    if mega_redmine {
        e.desk.redmine_for("mega").expect("Redmine у Mega").set_config_key(Some(KEY.into()));
    }
    e
}

fn long_description() -> String {
    let mut s = String::from("Начало описания.\n");
    while s.chars().count() < PROMPT_DESCRIPTION + 500 {
        s.push_str("Строка описания задачи. ");
    }
    s.push_str("КОНЕЦ-ОПИСАНИЯ");
    s
}

async fn serve(d: &Arc<crate::Desk>) -> String {
    let app = crate::app::router(d.clone()).layer(axum::middleware::from_fn_with_state(d.clone(), crate::app::guard)).layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://localhost:{}", addr.port())
}

async fn open_chat(http: &reqwest::Client, base: &str, body: Value) {
    let r = http.post(format!("{base}/api/claude/sessions")).header("origin", "http://localhost:5173").json(&body).send().await.unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
}

#[test]
fn render_shows_everything_and_says_when_empty() {
    let raw: crate::types::RedmineIssueDetail = RedmineIssueDetail {
        issue: crate::types::RedmineIssue {
            id: ID,
            url: "https://r/issues/12345".into(),
            subject: "Кнопка".into(),
            tracker: "Фича".into(),
            status: crate::types::IssueStatus { id: 2, name: "В работе".into(), is_closed: false },
            stage: crate::types::Stage::Dev,
            priority: "Нормальный".into(),
            project: "Acme".into(),
            author: "Аня".into(),
            assigned_to: None,
            vectors: vec![],
            created_on: "c".into(),
            updated_on: "u".into(),
            ext: Default::default(),
        },
        description: long_description(),
        journals: (0..15).map(|i| crate::types::Journal { id: i, user: "Аня".into(), created_on: format!("d{i}"), notes: format!("заметка {i}"), changes: vec![] }).collect(),
        attachments: vec![],
    };
    let p = render(&raw, View::PROMPT, &[]);
    assert!(p.contains("Начало описания.") && !p.contains("КОНЕЦ-ОПИСАНИЯ") && p.contains("clipped") && p.contains(TOOL_NAME), "{}", &p[p.len() - 600..]);
    assert!(p.contains("last 10 of 15") && p.contains("заметка 14") && !p.contains("заметка 4\n"), "{p}");
    let full = render(&raw, View::FULL, &[]);
    assert!(full.contains("КОНЕЦ-ОПИСАНИЯ") && full.contains("заметка 0") && !full.contains("clipped"));
    let mut empty = raw.clone();
    empty.description = "  ".into();
    assert!(render(&empty, View::PROMPT, &[]).contains("no description in Redmine — not a loading error"));
    let f = failed(ID, "Redmine ответил 500");
    assert!(f.contains("The Redmine description did not load: Redmine ответил 500") && f.contains(TOOL) && f.contains("do not guess"));
}

/// Чат задачи Redmine: задача целиком — в системном промпте нового чата и `--resume`; Redmine
/// упал — агенту причина и инструмент, владельцу заметка, ключа нигде нет.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redmine_chat_gets_description_on_new_and_resumed_session() {
    let (fake, rbase) = FakeRedmine::start(&long_description()).await;
    let e = env(&rbase, false);
    let d = e.desk.clone();
    let base = serve(&d).await;
    let http = reqwest::Client::new();

    open_chat(&http, &base, json!({ "projectId": MAIN_PROJECT, "taskKey": ID.to_string() })).await;
    let s = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!(s.task_key.as_deref(), Some("12345"));
    let a = &s.setup.append;
    assert!(a.contains("<redmine-issue id=\"12345\">") && a.contains("Кнопка оплаты") && a.contains("Начало описания."), "{a}");
    assert!(a.contains("Уточнение: кнопка синяя.") && a.contains("Статус: Новая → В работе") && a.contains("макет.png"), "{a}");
    assert!(a.contains("vector Billing") && a.contains("assignee Боря"));
    assert!(!a.contains(KEY));
    assert!(s.setup.allowed_tools.iter().any(|t| t == TOOL), "{:?}", s.setup.allowed_tools);

    // `--resume` (продолжить, перезапуск панели, возврат модели): задача снова в промпте.
    open_chat(&http, &base, json!({ "projectId": MAIN_PROJECT, "taskKey": "12345", "resume": "sdk-old" })).await;
    let s = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!(s.resume.as_deref(), Some("sdk-old"));
    assert!(s.setup.append.contains("Начало описания."), "{}", s.setup.append);

    // Чат без задачи и чат не-Redmine проекта — без блока.
    open_chat(&http, &base, json!({ "projectId": MAIN_PROJECT })).await;
    assert!(!e.fake.created.lock().unwrap().last().unwrap().setup.append.contains("<redmine-issue"));

    // Redmine недоступен: агенту — что не загрузилось и почему; владельцу — заметка в ленте.
    fake.set_ok(false);
    d.redmine.clear_cache();
    open_chat(&http, &base, json!({ "projectId": MAIN_PROJECT, "taskKey": "12345" })).await;
    let s = e.fake.created.lock().unwrap().last().cloned().unwrap();
    let a = &s.setup.append;
    assert!(a.contains("loaded=\"false\"") && a.contains("The Redmine description did not load") && a.contains("500") && a.contains(TOOL), "{a}");
    assert!(!a.contains(KEY));
    let notices = e.fake.notices.lock().unwrap().clone();
    assert!(notices.iter().any(|(_, t)| t.contains("Описание из Redmine не загрузилось (задача #12345)") && !t.contains(KEY)), "{notices:?}");
}

/// Новый разговор вместо слишком большого (`executor envelope exceeds 4 MiB`) и перезапуск чата с
/// новыми MCP: задача Redmine — снова в системном промпте (раньше новый разговор её терял).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_conversation_and_mcp_restart_keep_the_issue() {
    let (_fake, rbase) = FakeRedmine::start("Сделать кнопку оплаты синей.").await;
    let e = env(&rbase, false);
    let d = e.desk.clone();
    let setup = crate::app::session_setup(&d, MAIN_PROJECT).unwrap();
    let launch = crate::app::launch(&d, MAIN_PROJECT).unwrap();
    let st: SessionState = d
        .claude()
        .create_session(crate::claude_api::CreateSession {
            project_id: MAIN_PROJECT.into(),
            task_key: Some(ID.to_string()),
            coordinator: false,
            title: "#12345".into(),
            resume: None,
            permission_mode: None,
            model: None,
            history: vec![],
            setup,
            launch,
        })
        .await
        .unwrap();
    let env = crate::failover_desk::DeskFailoverEnv::shared(&d);
    tokio::time::timeout(std::time::Duration::from_secs(20), env.restart(&st, crate::failover::Role::Default, None, true)).await.expect("restart висит").unwrap();
    let s = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(s.resume.is_none(), "новый разговор");
    assert!(s.setup.append.contains("Сделать кнопку оплаты синей."), "{}", s.setup.append);

    let last = e.fake.sessions.lock().unwrap().last().unwrap().id.clone();
    let st = d.claude().session(&last).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), crate::project_mcp::ops::restart_session(&d, &st.id)).await.expect("restart_session висит").unwrap();
    let s = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(s.resume.is_some() && s.setup.append.contains("Сделать кнопку оплаты синей."), "{}", s.setup.append);
}

/// Инструмент `redmine_issue`: описание без обрезки, все комментарии, вложения файлами; только у
/// проектов с Redmine; ошибка — понятная, без ключа.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redmine_issue_tool() {
    let (fake, rbase) = FakeRedmine::start(&long_description()).await;
    let e = env(&rbase, false);
    let d = e.desk.clone();
    let chat = crate::board::Caller { project: MAIN_PROJECT.into(), role: crate::board::Role::Chat, chat: None };
    let r = crate::board::mcp::call(&d, &chat, TOOL_NAME, &json!({ "id": ID, "download": true })).await.unwrap();
    let text = r.as_str().unwrap();
    assert!(text.contains("КОНЕЦ-ОПИСАНИЯ") && text.contains("Уточнение: кнопка синяя."), "{}", &text[..300]);
    let file = text.lines().find(|l| l.contains("макет.png")).unwrap();
    let path = file.split("file: ").nth(1).unwrap_or_else(|| panic!("{file}"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "PNG");
    // «#12345» строкой — тоже.
    assert!(crate::board::mcp::call(&d, &chat, TOOL_NAME, &json!({ "id": "#12345" })).await.is_ok());

    let list = crate::board::mcp::handle(&d, &chat, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap();
    assert!(list["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == TOOL_NAME));
    let mega = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Chat, chat: None };
    let list = crate::board::mcp::handle(&d, &mega, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap();
    assert!(!list["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == TOOL_NAME), "у проекта без Redmine инструмента нет");

    fake.set_ok(false);
    let err = crate::board::mcp::call(&d, &chat, TOOL_NAME, &json!({ "id": ID })).await.unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("Описание из Redmine не загрузилось") && msg.contains("500") && !msg.contains(KEY), "{msg}");
}

/// Задача доски из Redmine (владелец «На доску», куратор и чат через `create_task`): агент получает
/// свежую задачу из Redmine; не загрузилась — причина агенту и запись в истории задачи.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn board_task_from_redmine_gets_issue() {
    let (fake, rbase) = FakeRedmine::start(&long_description()).await;
    let e = env(&rbase, true);
    let d = e.desk.clone();
    assert!(crate::board::native(&d.config(), "mega") && enabled(&d, "mega"));

    // Куратор: redmine — параметром; чат — по заголовку «#12345 …».
    let curator = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Curator, chat: None };
    let r = crate::board::mcp::call(&d, &curator, "create_task", &json!({ "title": "кнопка", "description": "коротко", "redmine": ID })).await.unwrap();
    let cur_id = r["id"].as_str().unwrap().to_string();
    assert_eq!(d.board.task("mega", &cur_id).unwrap().redmine, Some(ID));
    let chat = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Chat, chat: None };
    let r = crate::board::mcp::call(&d, &chat, "create_task", &json!({ "title": "#12345 кнопка" })).await.unwrap();
    assert_eq!(d.board.task("mega", r["id"].as_str().unwrap()).unwrap().redmine, Some(ID));
    // У проекта без Redmine номер не привязывается.
    let e2 = env(&rbase, false);
    let c2 = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Curator, chat: None };
    let r = crate::board::mcp::call(&e2.desk, &c2, "create_task", &json!({ "title": "x", "redmine": ID })).await.unwrap();
    assert_eq!(e2.desk.board.task("mega", r["id"].as_str().unwrap()).unwrap().redmine, None);

    // Запуск агента: описание из Redmine (целиком до предела) и комментарии — в промпте.
    let ctx = crate::board::engine::ctx(&d, "mega").unwrap();
    crate::board::engine::ensure_task_session(&d, &ctx, &cur_id).await.unwrap();
    let s = e.fake.created.lock().unwrap().last().cloned().unwrap();
    let a = &s.setup.append;
    assert!(a.contains("Description:\nкоротко") && a.contains("Redmine issue #12345") && a.contains("Начало описания.") && a.contains("Уточнение: кнопка синяя."), "{a}");
    assert!(s.setup.allowed_tools.iter().any(|t| t == "mcp__slvs"), "инструменты slvs (и redmine_issue) агенту разрешены");

    // Описание задачи доски уже содержит описание Redmine — второй раз не повторяется.
    *fake.description.lock().unwrap() = "Короткое описание из Redmine.".into();
    d.redmine_for("mega").unwrap().clear_cache();
    let n = crate::board::engine::NewTask { title: "из Redmine".into(), description: "Задача Redmine #12345\n\nКороткое описание из Redmine.".into(), redmine: Some(ID), source: "redmine".into(), ..Default::default() };
    let t = crate::board::engine::create_task(&d, "mega", n).await.unwrap();
    crate::board::engine::ensure_task_session(&d, &ctx, &t.id).await.unwrap();
    let a = e.fake.created.lock().unwrap().last().cloned().unwrap().setup.append;
    assert_eq!(a.matches("Короткое описание из Redmine.").count(), 1, "{a}");
    assert!(a.contains("same as the task description above"));

    // Redmine недоступен: агенту — причина и инструмент, владельцу — запись в истории задачи.
    fake.set_ok(false);
    d.redmine_for("mega").unwrap().clear_cache();
    let n = crate::board::engine::NewTask { title: "ещё".into(), redmine: Some(ID), ..Default::default() };
    let t = crate::board::engine::create_task(&d, "mega", n).await.unwrap();
    crate::board::engine::ensure_task_session(&d, &ctx, &t.id).await.unwrap();
    let a = e.fake.created.lock().unwrap().last().cloned().unwrap().setup.append;
    assert!(a.contains("The Redmine description did not load") && a.contains(TOOL), "{a}");
    let h = d.board.task("mega", &t.id).unwrap().history;
    assert!(h.iter().any(|x| x.kind == "redmine" && x.text.contains("не загрузилось") && !x.text.contains(KEY)), "{h:?}");
}

/// «На доску» из задачи Redmine у перенесённого Main (доска agtx в настройках выключена, agtx не
/// установлен): задача — на своей доске Main, с номером Redmine и выбранным репозиторием.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redmine_to_board_lands_on_native_board_of_migrated_main() {
    let (_fake, rbase) = FakeRedmine::start("Сделать кнопку").await;
    let e = crate::board::redmine_store_tests::store_env(&rbase, |s| {
        let b = s["projects"].as_array_mut().unwrap().iter_mut().find(|p| p["id"] == MAIN_PROJECT).unwrap();
        b.as_object_mut().unwrap().remove("redmineBoard");
        b["repos"] = json!([]);
    });
    let d = e.desk.clone();
    let base = crate::board::redmine_store_tests::serve(&d).await;
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().unwrap();
    let p: Value = http.get(format!("{base}/api/p/{MAIN_PROJECT}/redmine/{ID}/board")).send().await.unwrap().json().await.unwrap();
    assert_eq!(p["choice"]["available"], json!(["acme-api", "acme-web"]), "{p}");
    assert_eq!(p["choice"]["suggested"], json!(["acme-web"]), "по вектору Billing: {p}");
    let r = http
        .post(format!("{base}/api/p/{MAIN_PROJECT}/redmine/{ID}/board"))
        .header("origin", "http://localhost:5173")
        .json(&json!({ "repos": ["acme-web"], "attachments": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    // Неизвестный репозиторий — понятная ошибка со списком.
    let r = http.post(format!("{base}/api/p/{MAIN_PROJECT}/redmine/{ID}/board")).header("origin", "http://localhost:5173").json(&json!({ "repos": ["nope"] })).send().await.unwrap();
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("acme-api, acme-web"));
    let tasks = d.board.get(MAIN_PROJECT).tasks.clone();
    assert_eq!(tasks.len(), 1);
    let t = &tasks[0];
    assert_eq!((t.redmine, t.repo_name.as_deref(), t.source.as_str()), (Some(ID), Some("acme-web"), "redmine"));
    assert!(t.title.starts_with(&format!("#{ID} ")), "{}", t.title);
}

/// Проект с Redmine без репозиториев: «На доску», «+ задача» и доска — с причиной, что добавить в настройках.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_repos_gives_visible_reason() {
    let (_fake, rbase) = FakeRedmine::start("x").await;
    let e = crate::board::redmine_store_tests::store_env(&rbase, |s| {
        let b = s["projects"].as_array_mut().unwrap().iter_mut().find(|p| p["id"] == MAIN_PROJECT).unwrap();
        // Владелец указал папку, которая не git-репозиторий: починка не трогает заданное.
        b["repos"] = json!(["~/vault"]);
    });
    let d = e.desk.clone();
    assert!(!crate::board::native(&d.config(), MAIN_PROJECT));
    let list = crate::projects::list_projects(&d.config(), &Default::default());
    assert!(list[0].features.board, "вкладка доски видна — на ней причина");
    let base = crate::board::redmine_store_tests::serve(&d).await;
    let http = reqwest::Client::new();
    for (method, path, body) in [
        ("POST", format!("/api/p/{MAIN_PROJECT}/board/tasks"), json!({ "title": "x" })),
        ("GET", format!("/api/p/{MAIN_PROJECT}/board"), json!(null)),
        ("POST", format!("/api/p/{MAIN_PROJECT}/redmine/{ID}/board"), json!({ "repos": ["acme-web"] })),
        ("GET", format!("/api/p/{MAIN_PROJECT}/redmine/{ID}/board"), json!(null)),
    ] {
        let rq = if method == "GET" { http.get(format!("{base}{path}")) } else { http.post(format!("{base}{path}")).json(&body) };
        let r = rq.header("origin", "http://localhost:5173").send().await.unwrap();
        assert_eq!(r.status(), 400, "{path}");
        let text = r.text().await.unwrap();
        assert!(text.contains("не git-репозиторий") && text.contains("настройках проекта"), "{path}: {text}");
    }
    let chat = crate::board::Caller { project: MAIN_PROJECT.into(), role: crate::board::Role::Curator, chat: None };
    let err = crate::board::mcp::call(&d, &chat, "create_task", &json!({ "title": "x" })).await.unwrap_err();
    assert!(format!("{err:#}").contains("настройках проекта"), "{err:#}");
}

/// «Создать заметку» на странице задачи Redmine и `create_task_note` чата задачи — одна и та же заметка.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn note_button_and_tool_make_the_same_note() {
    let mut notes = Vec::new();
    for by_tool in [false, true] {
        let (_fake, rbase) = FakeRedmine::start("Сделать кнопку").await;
        let e = crate::board::redmine_store_tests::store_env(&rbase, |_| {});
        let d = e.desk.clone();
        let note = if by_tool {
            let chat = crate::board::Caller { project: MAIN_PROJECT.into(), role: crate::board::Role::Chat, chat: None };
            crate::board::mcp::call(&d, &chat, "create_task_note", &json!({ "redmine": ID, "repos": ["acme-web"], "branch": "feature/12345" })).await.unwrap()
        } else {
            let base = crate::board::redmine_store_tests::serve(&d).await;
            let r = reqwest::Client::new()
                .post(format!("{base}/api/tasks/{ID}/note"))
                .header("origin", "http://localhost:5173")
                .json(&json!({ "projects": ["acme-web"], "branch": "feature/12345" }))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200);
            r.json().await.unwrap()
        };
        let path = note["absPath"].as_str().unwrap_or_else(|| panic!("{note}")).to_string();
        let text = std::fs::read_to_string(&path).unwrap().replace(&rbase, "<redmine>");
        let plan = std::fs::read_to_string(std::path::Path::new(&d.config().vault_path).join(&d.config().vault.plan_file)).unwrap_or_default();
        notes.push((note["relPath"].clone(), text, plan.contains(&format!("{ID}"))));
    }
    assert_eq!(notes[0], notes[1], "кнопка и инструмент — одна заметка (и одинаково с «Планом работ»)");
}
