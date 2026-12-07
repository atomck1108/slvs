//! Внешние агенты (`external.rs`): токены хэшем, права, отзыв, доступ не с localhost, источник
//! задачи и заметка куратору, `wait_task`, маскировка токена в журнале.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::external::{self, mask_in, mask_token, Scope, FILE, PREFIX};
use super::tests::{env_with, settle, task, Env};

async fn serve(d: &Arc<crate::Desk>, remote: bool) -> String {
    let app = crate::app::router(d.clone())
        .layer(axum::middleware::from_fn_with_state(d.clone(), crate::app::guard))
        .layer(axum::Extension(crate::app::Remote(remote)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://localhost:{}", addr.port())
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap()
}

/// JSON-RPC на `/mcp/external`: статус и тело.
async fn rpc(base: &str, token: &str, method: &str, params: Value) -> (u16, Value) {
    let r = http().post(format!("{base}/mcp/external")).bearer_auth(token).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).send().await.unwrap();
    let status = r.status().as_u16();
    (status, r.json().await.unwrap_or(Value::Null))
}

/// `tools/call`: текст результата и `isError`.
async fn call(base: &str, token: &str, name: &str, args: Value) -> (String, bool) {
    let (status, v) = rpc(base, token, "tools/call", json!({ "name": name, "arguments": args })).await;
    assert_eq!(status, 200, "{name}: {v}");
    (v["result"]["content"][0]["text"].as_str().unwrap_or("").to_string(), v["result"]["isError"].as_bool().unwrap_or(false))
}

fn tool_names(v: &Value) -> Vec<String> {
    v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

fn token(e: &Env, name: &str, scope: Scope) -> String {
    e.desk.external.create(name, scope, &[]).unwrap().0
}

#[test]
fn masking_hides_token() {
    let t = format!("{PREFIX}AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_xyz");
    let m = mask_token(&t);
    assert!(m.starts_with(PREFIX) && m.ends_with('…'), "{m}");
    assert!(!m.contains("EfGh"), "{m}");
    assert_eq!(mask_token("Bearer-что-то"), "•••");
    assert_eq!(mask_token(""), "");
    let line = format!("ошибка: токен {t}, ещё раз {t}.");
    let masked = mask_in(&line);
    assert!(!masked.contains(&t), "{masked}");
    assert_eq!(masked, format!("ошибка: токен {m}, ещё раз {m}."));
}

#[test]
fn only_hash_on_disk_and_revoke() {
    let e = env_with("pr", 2);
    let (t, item) = e.desk.external.create("terminal", Scope::Read, &[]).unwrap();
    assert!(t.starts_with(PREFIX) && t.len() > PREFIX.len() + 40);
    let disk = std::fs::read_to_string(e.desk.paths.data_dir.join(FILE)).unwrap();
    assert!(!disk.contains(&t), "токен открытым текстом на диске: {disk}");
    assert!(disk.contains(&external::hash(&t)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(e.desk.paths.data_dir.join(FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    // Список — без хэша, с маской.
    let list = serde_json::to_string(&e.desk.external.list()).unwrap();
    assert!(!list.contains(&external::hash(&t)) && !list.contains(&t));
    assert_eq!(item.hint, mask_token(&t));
    // Имя — одно на токен.
    assert!(e.desk.external.create("Terminal", Scope::Manage, &[]).is_err());
    assert_eq!(e.desk.external.check(&t).map(|a| a.name), Some("terminal".into()));
    assert!(e.desk.external.list()[0].last_used_at.is_some());
    assert!(e.desk.external.revoke(&item.id));
    assert!(e.desk.external.check(&t).is_none());
    // После перезапуска — тот же список (пусто).
    assert!(external::External::load(&e.desk.paths.data_dir).list().is_empty());
}

#[tokio::test]
async fn unknown_and_revoked_tokens_get_401() {
    let e = env_with("pr", 2);
    let base = serve(&e.desk, false).await;
    assert_eq!(rpc(&base, "", "tools/list", json!({})).await.0, 401);
    assert_eq!(rpc(&base, &format!("{PREFIX}nope-nope-nope-nope"), "tools/list", json!({})).await.0, 401);
    let t = token(&e, "term", Scope::Read);
    assert_eq!(rpc(&base, &t, "tools/list", json!({})).await.0, 200);
    let id = e.desk.external.list()[0].id.clone();
    // Отзыв через API карточки.
    let r = http().delete(format!("{base}/api/external-agents/tokens/{id}")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(rpc(&base, &t, "tools/list", json!({})).await.0, 401);
    // Токен сессии панели (`/mcp/board`) сюда не подходит, и наоборот.
    let board_token = e.desk.board.issue_token(crate::board::Caller { project: "mega".into(), role: crate::board::Role::Curator, chat: None });
    assert_eq!(rpc(&base, &board_token, "tools/list", json!({})).await.0, 401);
}

#[tokio::test]
async fn read_scope_cannot_create_or_start() {
    let e = env_with("pr", 2);
    let base = serve(&e.desk, false).await;
    let t = token(&e, "reader", Scope::Read);
    let (_, v) = rpc(&base, &t, "tools/list", json!({})).await;
    let names = tool_names(&v);
    for n in ["list_projects", "list_tasks", "get_task", "read_task_output", "wait_task"] {
        assert!(names.contains(&n.to_string()), "{n}: {names:?}");
    }
    for n in ["create_task", "start_task", "send_to_task", "cancel_task", "report", "ask_curator", "plan_set", "answer_permission"] {
        assert!(!names.contains(&n.to_string()), "{n}: {names:?}");
    }
    let id = crate::board::engine::create_task(&e.desk, "mega", super::tests::new_task("готовая")).await.unwrap().id;
    let (text, err) = call(&base, &t, "create_task", json!({ "project": "mega", "title": "x" })).await;
    assert!(err && text.contains("Нет прав"), "{text}");
    let (text, err) = call(&base, &t, "start_task", json!({ "project": "mega", "task_id": id })).await;
    assert!(err && text.contains("Нет прав"), "{text}");
    assert_eq!(task(&e, &id).status, "backlog");
    assert_eq!(e.desk.board.get("mega").tasks.len(), 1);
    // Инструменты сессий панели — и вызовом нельзя.
    let (text, err) = call(&base, &t, "report", json!({ "text": "x" })).await;
    assert!(err && text.contains("недоступен"), "{text}");
    // Чтение работает.
    let (text, err) = call(&base, &t, "list_tasks", json!({ "project": "mega" })).await;
    assert!(!err && text.contains("готовая"), "{text}");
    let (text, err) = call(&base, &t, "list_tasks", json!({ "project": "nope" })).await;
    assert!(err && text.contains("list_projects"), "{text}");
}

#[tokio::test]
async fn remote_needs_checkbox() {
    let e = env_with("pr", 2);
    let base = serve(&e.desk, true).await;
    let t = token(&e, "lan", Scope::Read);
    let (status, v) = rpc(&base, &t, "tools/list", json!({})).await;
    assert_eq!(status, 403, "{v}");
    // Карточка — и с телефона, но только с привязанного устройства.
    assert_eq!(http().get(format!("{base}/api/external-agents")).send().await.unwrap().status(), 401);
    let (code, _) = e.desk.devices.create_pair_code();
    let (_, device) = e.desk.devices.redeem(&code, "телефон", None).unwrap();
    let cookie = format!("{}={device}", crate::devices::DEVICE_COOKIE);
    let r = http().post(format!("{base}/api/external-agents/settings")).header("cookie", &cookie).json(&json!({ "allowRemote": true })).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(e.desk.external.allow_remote());
    assert_eq!(rpc(&base, &t, "tools/list", json!({})).await.0, 200);
    // Локально чужой Host не проходит (DNS rebinding).
    let local = serve(&e.desk, false).await;
    let r = http().post(format!("{local}/mcp/external")).header("host", "evil.example").bearer_auth(&t).json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })).send().await.unwrap();
    assert_eq!(r.status(), 403);
}

/// Настройки — и с привязанного телефона (без cookie устройства — 401); только с ПК — снимок перед
/// перезапуском. 404/422 значит, что запрос дошёл до обработчика.
#[tokio::test]
async fn phone_settings_need_device() {
    let e = env_with("pr", 2);
    let base = serve(&e.desk, true).await;
    let (code, _) = e.desk.devices.create_pair_code();
    let (_, device) = e.desk.devices.redeem(&code, "телефон", None).unwrap();
    let cookie = format!("{}={device}", crate::devices::DEVICE_COOKIE);
    let get = |path: &str| http().get(format!("{base}{path}"));
    let post = |path: &str| http().post(format!("{base}{path}")).json(&json!({}));
    let cases = [
        (get("/api/telegram"), 200),
        (get("/api/ui/render-mode"), 200),
        (get("/api/remote/status"), 200),
        (http().delete(format!("{base}/api/remote/devices/nope")), 404),
        (post("/api/cliproxy/admin/providers"), 422),
        (post("/api/update/prepare-restart"), 403),
    ];
    for (req, paired) in cases {
        let unpaired = req.try_clone().unwrap().send().await.unwrap();
        assert_eq!(unpaired.status(), 401, "{}", unpaired.url());
        let r = req.header("cookie", &cookie).send().await.unwrap();
        assert_eq!(r.status(), paired, "{}", r.url());
    }
    let tg: Value = get("/api/telegram").header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert!(tg.get("tokenSet").is_some() && tg.get("token").is_none(), "{tg}");
}

#[tokio::test]
async fn manage_creates_marked_task_and_curator_is_told() {
    let e = env_with("pr", 2);
    let base = serve(&e.desk, false).await;
    // Токен — через API карточки: показан один раз в ответе.
    let r: Value = http().post(format!("{base}/api/external-agents/tokens")).json(&json!({ "name": "claude-term", "scope": "manage" })).send().await.unwrap().json().await.unwrap();
    let t = r["created"]["token"].as_str().unwrap().to_string();
    assert!(r["url"].as_str().unwrap().ends_with("/mcp/external"), "{r}");
    let again: Value = http().get(format!("{base}/api/external-agents")).send().await.unwrap().json().await.unwrap();
    assert!(!again.to_string().contains(&t), "токен показан второй раз: {again}");
    assert_eq!(again["tokens"][0]["scope"], "manage");

    let (text, err) = call(&base, &t, "list_projects", json!({})).await;
    assert!(!err && text.contains("\"mega\""), "{text}");
    let (text, err) = call(&base, &t, "create_task", json!({ "project": "Mega", "title": "Из терминала", "description": "проверка" })).await;
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    let tk = task(&e, &id);
    assert_eq!(tk.source, "external:claude-term");
    assert_eq!(tk.status, "backlog");
    settle().await;
    let inbox = e.desk.board.get("mega").curator.inbox.clone();
    assert!(inbox.iter().any(|n| n.text.starts_with("[доска]") && n.text.contains("внешним агентом «claude-term»")), "{inbox:?}");

    // wait_task видит запуск задачи (смену фазы).
    let (b2, t2, id2) = (base.clone(), t.clone(), id.clone());
    let waiter = tokio::spawn(async move { call(&b2, &t2, "wait_task", json!({ "project": "mega", "task_id": id2, "timeout_secs": 15 })).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let number = tk.number;
    let (text, err) = call(&base, &t, "start_task", json!({ "project": "mega", "task_id": format!("#{number}") })).await;
    assert!(!err, "{text}");
    // Ответ запуска несёт phase_status — база для следующего wait_task.
    let s: Value = serde_json::from_str(&text).unwrap();
    assert!(s.get("phase_status").is_some(), "{s}");
    let (text, err) = waiter.await.unwrap();
    assert!(!err, "{text}");
    let w: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(w["changed"], true, "{w}");
    assert_eq!(w["from"]["status"], "backlog");
    assert_eq!(w["now"]["status"], "planning");
    let inbox = e.desk.board.get("mega").curator.inbox.clone();
    assert!(inbox.iter().any(|n| n.text.contains("внешний агент «claude-term» запустил")), "{inbox:?}");

    // Без смены — таймаут.
    let (text, _) = call(&base, &t, "wait_task", json!({ "project": "mega", "task_id": id, "until": "done", "timeout_secs": 1 })).await;
    let w: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(w["changed"], false, "{w}");
    assert_eq!(w["timeout"], true);
}

/// Буфер журнала для проверки маскировки.
#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn token_never_in_log() {
    let buf = Buf::default();
    let w = buf.clone();
    let sub = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_ansi(false).with_writer(move || w.clone()).finish();
    let _guard = tracing::subscriber::set_default(sub);
    tracing::callsite::rebuild_interest_cache();
    tracing::info!("probe-external");
    let e = env_with("pr", 2);
    let base = serve(&e.desk, false).await;
    let (t, _) = e.desk.external.create("logged", Scope::Read, &[]).unwrap();
    assert_eq!(rpc(&base, &t, "tools/list", json!({})).await.0, 200);
    let _ = call(&base, &t, "list_tasks", json!({ "project": "mega" })).await;
    let _ = call(&base, &t, "create_task", json!({ "project": "mega", "title": t.clone() })).await;
    e.desk.external.revoke(&e.desk.external.list()[0].id);
    assert_eq!(rpc(&base, &t, "tools/list", json!({})).await.0, 401);
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    // Подписчик пишет (строки самого модуля могут не попасть: кэш tracing общий у параллельных тестов).
    assert!(log.contains("probe-external"), "{log}");
    assert!(!log.contains(&t), "токен в журнале: {log}");
    // Строка отказа — с маской, без токена.
    let line = external::rejected_line(&t);
    assert!(line.contains(&mask_token(&t)) && !line.contains(&t), "{line}");
    assert!(external::rejected_line("  ").ends_with("(нет)"));
}

#[tokio::test]
async fn token_limited_to_its_projects() {
    let e = env_with("pr", 2);
    let base = serve(&e.desk, false).await;
    let id = crate::board::engine::create_task(&e.desk, "mega", super::tests::new_task("тайная")).await.unwrap().id;
    // Допущен к чужому проекту — mega не видно.
    let other = e.desk.external.create("other", Scope::Manage, &["elsewhere".into()]).unwrap().0;
    let (text, err) = call(&base, &other, "list_projects", json!({})).await;
    assert!(!err && !text.contains("mega"), "{text}");
    for (tool, args) in [
        ("list_tasks", json!({ "project": "mega" })),
        ("get_task", json!({ "project": "mega", "task_id": id })),
        ("read_task_output", json!({ "project": "mega", "task_id": id })),
        ("wait_task", json!({ "project": "mega", "task_id": id, "timeout_secs": 1 })),
        ("create_task", json!({ "project": "mega", "title": "x" })),
        ("start_task", json!({ "project": "mega", "task_id": id })),
        ("send_to_task", json!({ "project": "mega", "task_id": id, "message": "x" })),
        ("cancel_task", json!({ "project": "mega", "task_id": id })),
    ] {
        let (text, err) = call(&base, &other, tool, args).await;
        assert!(err && text.contains("Нет доступа к проекту"), "{tool}: {text}");
    }
    assert_eq!(e.desk.board.get("mega").tasks.len(), 1);
    assert_eq!(task(&e, &id).status, "backlog");
    // Допущен к mega — видно.
    let mine = e.desk.external.create("mine", Scope::Read, &["mega".into()]).unwrap().0;
    let (text, err) = call(&base, &mine, "list_projects", json!({})).await;
    assert!(!err && text.contains("\"mega\""), "{text}");
    let (text, err) = call(&base, &mine, "list_tasks", json!({ "project": "mega" })).await;
    assert!(!err && text.contains("тайная"), "{text}");
    // API карточки: несуществующий проект — 400, список проектов сохраняется.
    let r = http().post(format!("{base}/api/external-agents/tokens")).json(&json!({ "name": "bad", "scope": "read", "projects": ["nope"] })).send().await.unwrap();
    assert_eq!(r.status(), 400);
    let v: Value = http().get(format!("{base}/api/external-agents")).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["tokens"][1]["projects"], json!(["mega"]), "{v}");
    assert_eq!(v["projects"][0]["id"], "mega");
}
