//! Кнопки доски и текст — одно и то же (`actions.rs`): одна и та же задача, проведённая кнопками
//! владельца (HTTP-маршруты панели) и инструментами куратора и чата (MCP доски), приходит в одно
//! состояние доски, с тем же worktree и веткой, той же сессией агента, тем же промптом фазы и тем же
//! журналом. Отличаются только права: что владелец делает кнопкой сам, текстом — карточкой ему.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::tests::{env_conf, settle, Env};
use super::{Caller, Role};

const PID: &str = "mega";

/// id сессий в журнале задачи («сессия s3 на opus») у разных задач разные.
static SESSION: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| regex::Regex::new(r"сессия s\d+").unwrap());

/// Что видно от задачи: колонка, фаза, флаги, worktree/ветка, журнал (виды записей), промпт фазы.
fn snap(e: &Env, id: &str) -> Value {
    let t = e.desk.board.task(PID, id).unwrap();
    let mut kinds: Vec<String> = t.history.iter().map(|h| h.kind.clone()).collect();
    kinds.dedup();
    let sent: Vec<String> = t
        .session_id
        .as_deref()
        .map(|s| e.fake.sent_to(s).iter().map(|m| SESSION.replace_all(&m.replace(&t.id, "<id>").replace(&format!("#{} «", t.number), "#<n> «"), "сессия <s>").into_owned()).collect())
        .unwrap_or_default();
    let append = e
        .fake
        .created
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c.task_key.as_deref() == Some(&format!("board:{id}")))
        .map(|c| c.setup.append.replace(&t.id, "<id>").replace(&format!("#{} «", t.number), "#<n> «"));
    json!({
        "status": t.status, "phase": t.phase_status, "frozen": t.frozen, "priority": t.priority,
        "worktree": t.worktree.is_some(), "branch": t.branch.as_ref().map(|b| b.replace(&t.id, "<id>")),
        "history": kinds, "sent": sent, "append": append,
    })
}

async fn serve(d: &Arc<crate::Desk>) -> String {
    super::redmine_store_tests::serve(d).await
}

struct Ways {
    http: reqwest::Client,
    base: String,
}

impl Ways {
    /// Кнопка владельца: `POST /api/p/mega/board/tasks/:id/<path>`.
    async fn button(&self, id: &str, path: &str, body: Value) -> Value {
        let r = self
            .http
            .post(format!("{}/api/p/{PID}/board/tasks/{id}/{path}", self.base))
            .header("origin", "http://localhost:5173")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        assert_eq!(status, 200, "{path}: {v}");
        v
    }
}

async fn tool(e: &Env, role: Role, name: &str, args: Value) -> anyhow::Result<Value> {
    super::mcp::call(&e.desk, &Caller { project: PID.into(), role, chat: None }, name, &args).await
}

/// Одна и та же задача: кнопками, куратором, чатом.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn buttons_and_text_do_the_same() {
    let e = env_conf("merge", 6, json!({}), json!({}), json!({ "autoComplete": false }), json!({}));
    let base = serve(&e.desk).await;
    let w = Ways { http: reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap(), base };
    let mut ids = Vec::new();
    for _ in 0..3 {
        let t = super::engine::create_task(&e.desk, PID, super::tests::new_task("Кнопка")).await.unwrap();
        ids.push(t.id);
    }
    let (b, c, h) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
    let same = |step: &str| {
        let (sb, sc, sh) = (snap(&e, &b), snap(&e, &c), snap(&e, &h));
        assert_eq!(sb, sc, "{step}: кнопка и куратор");
        assert_eq!(sb, sh, "{step}: кнопка и чат");
        sb
    };

    // Важность.
    w.button(&b, "priority", json!({ "level": "high" })).await;
    tool(&e, Role::Curator, "set_priority", json!({ "task_id": c, "level": "high" })).await.unwrap();
    tool(&e, Role::Chat, "set_priority", json!({ "task_id": h, "level": "high" })).await.unwrap();
    assert_eq!(same("важность")["priority"], "high");

    // «В Planning» / start_task: worktree, ветка, сессия агента, промпт фазы.
    w.button(&b, "move", json!({ "action": "move_to_planning" })).await;
    tool(&e, Role::Curator, "start_task", json!({ "task_id": c })).await.unwrap();
    tool(&e, Role::Chat, "move_task", json!({ "task_id": h, "action": "planning" })).await.unwrap();
    settle().await;
    let s = same("в Planning");
    assert_eq!(s["status"], "planning");
    assert!(s["worktree"] == true && s["branch"].is_string() && s["append"].is_string(), "{s}");
    assert!(!s["sent"].as_array().unwrap().is_empty(), "промпт фазы ушёл агенту: {s}");

    // Заморозка и разморозка.
    w.button(&b, "freeze", json!({ "frozen": true })).await;
    tool(&e, Role::Curator, "freeze_task", json!({ "task_id": c, "frozen": true })).await.unwrap();
    tool(&e, Role::Chat, "freeze_task", json!({ "task_id": h, "frozen": true })).await.unwrap();
    settle().await;
    assert_eq!(same("заморозка")["frozen"], true);
    w.button(&b, "freeze", json!({ "frozen": false })).await;
    tool(&e, Role::Curator, "freeze_task", json!({ "task_id": c, "frozen": false })).await.unwrap();
    tool(&e, Role::Chat, "freeze_task", json!({ "task_id": h, "frozen": false })).await.unwrap();
    settle().await;
    same("разморозка");

    // Остановить агента.
    w.button(&b, "cancel", json!({})).await;
    tool(&e, Role::Curator, "cancel_task", json!({ "task_id": c })).await.unwrap();
    tool(&e, Role::Chat, "cancel_task", json!({ "task_id": h })).await.unwrap();
    settle().await;
    same("стоп");

    // В Done без слияния: worktree убирается, ветка остаётся.
    w.button(&b, "move", json!({ "action": "move_to_done" })).await;
    tool(&e, Role::Curator, "move_task", json!({ "task_id": c, "action": "done" })).await.unwrap();
    tool(&e, Role::Chat, "move_task", json!({ "task_id": h, "action": "move_to_done" })).await.unwrap();
    settle().await;
    let s = same("в Done");
    assert_eq!((s["status"].as_str(), s["worktree"].as_bool()), (Some("done"), Some(false)));
}

/// Что владелец делает кнопкой сам, текстом — карточкой ему; удалить чат не может.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_only_actions_go_to_owner_card() {
    let e = env_conf("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }), json!({}));
    let t = super::engine::create_task(&e.desk, PID, super::tests::new_task("Слить")).await.unwrap();
    for (role, name, args) in [
        (Role::Curator, "move_task", json!({ "task_id": t.id, "action": "move_to_done_and_merge", "skip_gate": true })),
        (Role::Chat, "open_pr", json!({ "task_id": t.id })),
    ] {
        let r = tool(&e, role.clone(), name, args).await.unwrap();
        assert_eq!(r["askedOwner"], true, "{name}: {r}");
        let task = e.desk.board.task(PID, &t.id).unwrap();
        assert_eq!(task.phase_status.as_deref(), Some("blocked"));
        assert!(task.blocked_reason.unwrap().starts_with("нужен владелец"), "{name}");
        assert_eq!(task.status, "backlog", "{name}: задача не тронута");
    }
    assert!(tool(&e, Role::Chat, "delete_task", json!({ "task_id": t.id })).await.is_err(), "удалить чат не может");
    tool(&e, Role::Curator, "delete_task", json!({ "task_id": t.id })).await.unwrap();
    assert!(e.desk.board.task(PID, &t.id).is_err());
}

/// Чат проекта видит те же действия доски, что кнопки; без Redmine — без заметки Redmine.
#[test]
fn chat_has_button_tools() {
    let e = env_conf("ask", 3, json!({}), json!({}), json!({}), json!({}));
    let names: Vec<String> = super::mcp::chat_tools(&e.desk, PID).iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    for n in ["create_task", "start_task", "move_task", "set_priority", "freeze_task", "cancel_task", "open_pr"] {
        assert!(names.iter().any(|x| x == n), "{n}: {names:?}");
    }
    assert!(!names.iter().any(|x| x == "delete_task" || x == "create_task_note"), "{names:?}");
    let setup = crate::app::session_setup(&e.desk, PID).unwrap();
    assert!(setup.append.contains(super::prompts::BUTTONS_LINE), "{}", setup.append);
}
