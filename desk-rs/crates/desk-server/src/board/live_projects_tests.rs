//! Проекты на лету: создание, правка, порядок и удаление со страницы настроек работают в том же
//! процессе — без перезапуска панели (`project_store::apply`, `Desk::set_config`).

use std::path::Path;

use serde_json::{json, Value};
use tower::ServiceExt;

use super::tests::{env_board, new_task, settle, Env};
use super::{engine, session};
use crate::claude_api::SessionStatus;

fn git(dir: &Path, args: &[&str]) {
    let out = desk_claude::command::std_command("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Доска `mega`, записанная в `projects.json`, и общие ключи в личном слое — как у установленной панели:
/// конфиг, собранный заново из файлов, совпадает с тем, что был при запуске.
fn env() -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let layer = json!({ "router": { "enabled": false }, "board": { "engine": "native", "maxParallel": 3, "autoComplete": false } });
    std::fs::write(dir.join("desk.config.json"), layer.to_string()).unwrap();
    let p = json!({ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo } });
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
    // Как при запуске установленной панели: конфиг собран из хранилища.
    let store = crate::project_store::current_store(&e.desk).unwrap();
    crate::project_store::apply(&e.desk, crate::project_store::validate(&e.desk, &store).unwrap());
    e
}

/// Новый git-репозиторий рядом с тестовым.
fn repo(e: &Env, name: &str) -> String {
    let dir = e._tmp.path().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "init"]);
    dir.to_string_lossy().into_owned()
}

/// Запрос через полный роутер панели (как из браузера).
async fn call(e: &Env, method: &str, path: &str, body: Value) -> (u16, Value) {
    let app = crate::app::router(e.desk.clone());
    let req = axum::http::Request::builder().method(method).uri(path).header("content-type", "application/json").body(axum::body::Body::from(body.to_string())).unwrap();
    let res = app.oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn project_ids(e: &Env) -> Vec<String> {
    let (status, v) = call(e, "GET", "/api/projects", Value::Null).await;
    assert_eq!(status, 200, "{v}");
    v.as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()).collect()
}

/// Проект из папки с git: сразу в `/api/projects`, у него доска, куратор и задача доходит до сессии.
#[tokio::test]
async fn created_project_works_without_restart() {
    let e = env();
    let mut events = e.desk.bus.subscribe();
    let path = repo(&e, "fresh");
    let (status, v) = call(&e, "POST", "/api/settings/projects", json!({ "source": "folder", "path": path, "id": "fresh", "name": "Fresh" })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["restartNeeded"], false, "проекты применяются без перезапуска: {v}");
    let mine = v["projects"].as_array().unwrap().iter().find(|p| p["id"] == "fresh").unwrap();
    assert_eq!(mine["running"], true, "{mine}");
    assert!(project_ids(&e).await.contains(&"fresh".to_string()));
    let mut changed = false;
    while let Ok(ev) = events.try_recv() {
        changed |= matches!(ev, crate::types::DeskEvent::ProjectsChanged);
    }
    assert!(changed, "фронт узнаёт о новом проекте событием");

    // Доска и задача нового проекта — в том же процессе.
    assert!(super::native(&e.desk.config(), "fresh"));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "fresh", new_task("первая")).await.unwrap();
    engine::move_task(&d, "fresh", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let task = e.desk.board.task("fresh", &t.id).unwrap();
    assert!(task.session_id.is_some(), "задача нового проекта запустилась: {} {:?}", task.status, task.blocked_reason);
    let (status, board) = call(&e, "GET", "/api/p/fresh/board", Value::Null).await;
    assert_eq!(status, 200, "{board}");

    // Куратор нового проекта открывается.
    let cur = session::ensure_curator(&d, "fresh", None).await.unwrap();
    assert_eq!(cur.project_id, "fresh");

    // Пустой проект (без папки) — тоже сразу в списке.
    let (status, v) = call(&e, "POST", "/api/settings/projects", json!({ "id": "blank", "name": "Blank" })).await;
    assert_eq!(status, 200, "{v}");
    assert!(project_ids(&e).await.contains(&"blank".to_string()));
}

/// Правка и порядок — со следующего запроса; удалённый проект пропадает, его сессии закрыты.
#[tokio::test]
async fn edit_order_and_delete_apply_at_once() {
    let e = env();
    let path = repo(&e, "second");
    let (status, v) = call(&e, "POST", "/api/settings/projects", json!({ "source": "folder", "path": path, "id": "second", "name": "Second" })).await;
    assert_eq!(status, 200, "{v}");

    let (status, v) = call(&e, "PUT", "/api/settings/projects/second", json!({ "name": "Второй", "git": "ask" })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["restartNeeded"], false, "{v}");
    assert_eq!(e.desk.config().project("second").unwrap().name, "Второй");

    let (status, v) = call(&e, "POST", "/api/settings/projects/order", json!({ "ids": ["second", "mega"] })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["restartNeeded"], false, "{v}");
    assert_eq!(project_ids(&e).await, vec!["second".to_string(), "mega".to_string()]);

    // Живые сессии проекта: куратор и задача.
    *e.fake.list_active.lock().unwrap() = true;
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "second", None).await.unwrap();
    let t = engine::create_task(&d, "second", new_task("работа")).await.unwrap();
    engine::move_task(&d, "second", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let task_sid = e.desk.board.task("second", &t.id).unwrap().session_id.unwrap();

    let (status, v) = call(&e, "DELETE", "/api/settings/projects/second", Value::Null).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["restartNeeded"], false, "{v}");
    assert_eq!(project_ids(&e).await, vec!["mega".to_string()]);
    assert!(e.desk.config().project("second").is_none());
    let closed = |id: &str| e.fake.sessions.lock().unwrap().iter().any(|s| s.id == id && s.status == SessionStatus::Closed);
    assert!(closed(&cur.id), "куратор удалённого проекта остановлен");
    assert!(closed(&task_sid), "сессия задачи удалённого проекта остановлена");
    settle().await;

    // Панель жива: оставшийся проект работает, доска удалённого — не найдена, а не 500.
    let (status, _) = call(&e, "GET", "/api/p/mega/board", Value::Null).await;
    assert_eq!(status, 200);
    let (status, _) = call(&e, "GET", "/api/p/second/board", Value::Null).await;
    assert!(status < 500, "доска удалённого проекта: {status}");
}

/// Общие ключи: модель — сразу, порт удалённого доступа — после перезапуска.
#[tokio::test]
async fn app_keys_restart_only_when_needed() {
    let e = env();
    let (status, v) = call(&e, "POST", "/api/settings/app", json!({ "claude.model": "sonnet" })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["restartNeeded"], false, "{v}");
    assert_eq!(e.desk.config().claude.model.as_deref(), Some("sonnet"));
    let (status, v) = call(&e, "POST", "/api/settings/app", json!({ "remote.port": 4999 })).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["restartNeeded"], true, "порт слушается с запуска: {v}");
}
