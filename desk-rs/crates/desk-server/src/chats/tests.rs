//! Удаление чатов: запись, закрытие открытой сессии, транскрипт только по `files`, отказ для куратора
//! и задачи доски, фильтры пачки, окно отмены, телефон без `files`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::claude_api::*;
use crate::Desk;

#[derive(Default)]
struct Fake {
    stored: Mutex<Vec<Value>>,
    live: Mutex<Vec<SessionState>>,
    closed: Mutex<Vec<String>>,
}

fn live_state(id: &str, sdk: &str) -> SessionState {
    SessionState {
        id: id.into(),
        sdk_session_id: Some(sdk.into()),
        project_id: "mega".into(),
        task_key: None,
        coordinator: false,
        title: "t".into(),
        status: SessionStatus::Idle,
        permission_mode: None,
        model: None,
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

impl Fake {
    fn ids(&self) -> Vec<String> {
        self.stored.lock().unwrap().iter().map(|v| v["sdkSessionId"].as_str().unwrap().to_string()).collect()
    }
}

#[async_trait]
impl ClaudeBackend for Fake {
    async fn create_session(&self, _: CreateSession) -> ClaudeResult<SessionState> {
        Err(ClaudeError::SessionNotFound)
    }
    fn session(&self, id: &str) -> Option<SessionState> {
        self.live.lock().unwrap().iter().find(|s| s.id == id).cloned()
    }
    fn subscribe(&self, _: &str) -> ClaudeResult<SessionEvents> {
        Err(ClaudeError::SessionNotFound)
    }
    async fn send(&self, _: &str, _: OutgoingMessage) -> ClaudeResult<()> {
        Ok(())
    }
    async fn answer(&self, _: &str, _: &str, _: PermissionAnswer) -> ClaudeResult<()> {
        Ok(())
    }
    async fn interrupt(&self, _: &str) -> ClaudeResult<()> {
        Ok(())
    }
    async fn set_mode(&self, _: &str, _: PermissionMode) -> ClaudeResult<()> {
        Ok(())
    }
    async fn close_session(&self, id: &str) {
        self.live.lock().unwrap().retain(|s| s.id != id);
        self.closed.lock().unwrap().push(id.into());
    }
    async fn close_all(&self) {}
    fn active_sessions(&self, _: Option<&str>, _: TaskFilter<'_>) -> Vec<SessionState> {
        self.live.lock().unwrap().clone()
    }
    async fn load_history(&self, _: &str, _: &str) -> ClaudeResult<Vec<ChatItem>> {
        Ok(vec![])
    }
    fn stored_sessions(&self, _: &str, _: Option<&str>) -> Vec<StoredSession> {
        self.all_stored_sessions()
    }
    fn find_stored_session(&self, id: &str) -> Option<StoredSession> {
        self.all_stored_sessions().into_iter().find(|s| s.sdk_session_id == id)
    }
    fn stored_session_count(&self, _: &str, _: &str) -> usize {
        0
    }
    fn all_stored_sessions(&self) -> Vec<StoredSession> {
        self.stored.lock().unwrap().iter().map(|v| serde_json::from_value(v.clone()).unwrap()).collect()
    }
    fn take_stored_sessions(&self, ids: &[String]) -> Vec<Value> {
        let mut list = self.stored.lock().unwrap();
        let (out, keep): (Vec<Value>, Vec<Value>) = list.drain(..).partition(|v| ids.iter().any(|i| v["sdkSessionId"] == i.as_str()));
        *list = keep;
        out
    }
    fn restore_stored_sessions(&self, entries: Vec<Value>) {
        self.stored.lock().unwrap().extend(entries);
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    desk: Arc<Desk>,
    fake: Arc<Fake>,
    claude: std::path::PathBuf,
}

const A: &str = "11111111-1111-4111-8111-111111111111";
const B: &str = "22222222-2222-4222-8222-222222222222";
const C: &str = "33333333-3333-4333-8333-333333333333";
const D: &str = "44444444-4444-4444-8444-444444444444";

fn user(text: &str) -> String {
    json!({ "type": "user", "message": { "role": "user", "content": text } }).to_string()
}
fn assistant(text: &str) -> String {
    json!({ "type": "assistant", "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] } }).to_string()
}
fn tool_result() -> String {
    json!({ "type": "user", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "x", "content": "ok" }] } }).to_string()
}

fn entry(id: &str, title: &str, last: &str, task: Option<&str>) -> Value {
    json!({ "sdkSessionId": id, "projectId": "mega", "taskKey": task, "cwd": "/w/m", "title": title, "createdAt": last, "lastActiveAt": last, "future": 7 })
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let fenv = crate::config::tests::fake_env(tmp.path());
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[json!({ "router": { "enabled": false } })]), &fenv, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(fenv));
    let fake = Arc::new(Fake::default());
    desk.set_claude(fake.clone());
    let claude = tmp.path().join("claude");
    desk.chats.configure(claude.clone(), Duration::from_millis(300));
    // Транскрипты: A — два хода, B — один ход (пустой), C — нет файла, D — два хода, свежий.
    let proj = claude.join("projects").join("-w-m");
    std::fs::create_dir_all(proj.join(A).join("subagents")).unwrap();
    std::fs::write(proj.join(A).join("subagents").join("agent-1.jsonl"), "{}\n").unwrap();
    std::fs::write(proj.join(format!("{A}.jsonl")), [user("раз"), assistant("1"), tool_result(), assistant("1b"), user("два"), assistant("2")].join("\n")).unwrap();
    std::fs::write(proj.join(format!("{B}.jsonl")), [user("привет"), assistant("да")].join("\n")).unwrap();
    std::fs::write(proj.join(format!("{D}.jsonl")), [user("раз"), assistant("1"), user("два"), assistant("2")].join("\n")).unwrap();
    std::fs::create_dir_all(claude.join("tasks").join(A)).unwrap();
    std::fs::create_dir_all(claude.join("todos")).unwrap();
    std::fs::write(claude.join("todos").join(format!("{A}-agent-{A}.json")), "[]").unwrap();
    // Журналы сессий: A — свой, D — свой.
    let logs = crate::diag::sessions_log_dir(&desk.paths.data_dir);
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("2026-01-01-p1.log"), format!("spawn\ninit сессия CLI {A}\n")).unwrap();
    std::fs::write(logs.join("2026-01-01-p4.log"), format!("init сессия CLI {D}\n")).unwrap();
    *fake.stored.lock().unwrap() = vec![
        entry(D, "свежий", &chrono::Utc::now().to_rfc3339(), None),
        entry(A, "старый", "2026-01-01T00:00:00.000Z", None),
        entry(B, "пустой", "2026-01-02T00:00:00.000Z", None),
        entry(C, "без файла", "2026-01-03T00:00:00.000Z", Some("issue:1")),
    ];
    Env { _tmp: tmp, desk, fake, claude }
}

async fn serve(desk: &Arc<Desk>, remote: bool) -> String {
    let app = crate::app::router(desk.clone()).layer(axum::Extension(crate::app::Remote(remote)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://{addr}")
}

fn a_transcript(e: &Env) -> std::path::PathBuf {
    e.claude.join("projects").join("-w-m").join(format!("{A}.jsonl"))
}

async fn after_window() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

#[test]
fn stats_count_prompts_and_turns() {
    let s = super::transcript_stats(&[user("раз"), assistant("1"), tool_result(), assistant("x"), user("два")].join("\n"));
    assert_eq!(s, super::TranscriptStats { user_messages: 2, turns: 1 });
    assert!(s.empty());
    assert!(super::transcript_stats("").empty());
    // JSON с пробелами тоже разбирается.
    let spaced = "{\"type\": \"user\", \"message\": {\"content\": \"a\"}}\n{\"type\": \"assistant\", \"message\": {}}";
    assert_eq!(super::transcript_stats(spaced).turns, 1);
}

#[tokio::test]
async fn list_shows_stats_and_locks() {
    let e = env();
    let list = super::list(&e.desk, Some("mega"));
    let a = list.iter().find(|c| c.session.sdk_session_id == A).unwrap();
    assert_eq!((a.user_messages, a.turns, a.empty, a.transcript), (2, 2, false, true));
    assert!(a.size > 0);
    let b = list.iter().find(|c| c.session.sdk_session_id == B).unwrap();
    assert!(b.empty);
    let c = list.iter().find(|c| c.session.sdk_session_id == C).unwrap();
    assert!(!c.transcript && c.empty);
    assert!(super::list(&e.desk, Some("other")).is_empty());
}

#[tokio::test]
async fn delete_entry_keeps_transcript_without_files() {
    let e = env();
    let base = serve(&e.desk, false).await;
    let http = reqwest::Client::new();
    let r: Value = http.delete(format!("{base}/api/claude/sessions/stored/{A}")).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["removed"][0]["sdkSessionId"], A);
    assert_eq!(r["files"], false);
    assert!(!e.fake.ids().contains(&A.to_string()));
    after_window().await;
    // Без files транскрипт остаётся (нужен `claude --resume`), журнал сессии — удалён.
    assert!(a_transcript(&e).exists());
    let logs = crate::diag::sessions_log_dir(&e.desk.paths.data_dir);
    assert!(!logs.join("2026-01-01-p1.log").exists());
    assert!(logs.join("2026-01-01-p4.log").exists());
    // Повторно — 404.
    let r = http.delete(format!("{base}/api/claude/sessions/stored/{A}")).send().await.unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn files_flag_deletes_transcript_and_sidecars_after_window() {
    let e = env();
    let base = serve(&e.desk, false).await;
    let http = reqwest::Client::new();
    let r = http.delete(format!("{base}/api/claude/sessions/stored/{A}?files=1")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    // В окне отмены файлы ещё на месте.
    assert!(a_transcript(&e).exists());
    after_window().await;
    assert!(!a_transcript(&e).exists());
    assert!(!e.claude.join("projects").join("-w-m").join(A).exists());
    assert!(!e.claude.join("tasks").join(A).exists());
    assert!(!e.claude.join("todos").join(format!("{A}-agent-{A}.json")).exists());
    // Чужие транскрипты не тронуты.
    assert!(e.claude.join("projects").join("-w-m").join(format!("{B}.jsonl")).exists());
}

#[tokio::test]
async fn open_session_is_closed_first() {
    let e = env();
    e.fake.live.lock().unwrap().push(live_state("p1", A));
    let base = serve(&e.desk, false).await;
    let r = reqwest::Client::new().delete(format!("{base}/api/claude/sessions/stored/{A}")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(*e.fake.closed.lock().unwrap(), vec!["p1".to_string()]);
    assert!(!e.fake.ids().contains(&A.to_string()));
}

#[tokio::test]
async fn curator_and_board_task_refused() {
    let e = env();
    e.desk
        .board
        .update("mega", |b| {
            b.curator.sdk_session_id = Some(D.into());
            b.tasks.push(crate::board::Task { id: "t1".into(), title: "Фича".into(), status: "running".into(), sdk_session_id: Some(B.into()), ..Default::default() });
        })
        .unwrap();
    let base = serve(&e.desk, false).await;
    let http = reqwest::Client::new();
    let r = http.delete(format!("{base}/api/claude/sessions/stored/{D}")).send().await.unwrap();
    assert_eq!(r.status(), 409);
    assert!(r.json::<Value>().await.unwrap()["error"].as_str().unwrap().contains("куратора"));
    let r = http.delete(format!("{base}/api/claude/sessions/stored/{B}")).send().await.unwrap();
    assert_eq!(r.status(), 409);
    assert!(r.json::<Value>().await.unwrap()["error"].as_str().unwrap().contains("Фича"));
    // Пачка тоже пропускает их с причиной.
    let r: Value = http.post(format!("{base}/api/claude/sessions/stored/cleanup")).json(&json!({ "ids": [B, D] })).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["removed"].as_array().unwrap().len(), 0);
    assert_eq!(r["skipped"].as_array().unwrap().len(), 2);
    assert!(r["undoToken"].is_null());
    // Задача закрыта — можно.
    e.desk.board.update_task("mega", "t1", |t| t.status = "done".into()).unwrap();
    let r = http.delete(format!("{base}/api/claude/sessions/stored/{B}")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    // Задача остановлена (cancel) — тоже.
    e.desk
        .board
        .update("mega", |b| {
            b.tasks.push(crate::board::Task {
                id: "t2".into(),
                title: "Стоп".into(),
                status: "running".into(),
                phase_status: Some("exited".into()),
                blocked_reason: Some("остановлена".into()),
                ..Default::default()
            })
        })
        .unwrap();
    e.fake.stored.lock().unwrap().push(entry("55555555-5555-4555-8555-555555555555", "x", "2026-01-01T00:00:00Z", Some("board:t2")));
    let r = http.delete(format!("{base}/api/claude/sessions/stored/55555555-5555-4555-8555-555555555555")).send().await.unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn cleanup_filters() {
    let e = env();
    let base = serve(&e.desk, false).await;
    let http = reqwest::Client::new();
    let url = format!("{base}/api/claude/sessions/stored/cleanup");
    // Без фильтров — отказ, ничего не удалено.
    assert_eq!(http.post(&url).json(&json!({})).send().await.unwrap().status(), 400);
    // Пустые: B (один ход) и C (нет транскрипта); A и D — нет.
    let r: Value = http.post(&url).json(&json!({ "project": "mega", "emptyOnly": true })).send().await.unwrap().json().await.unwrap();
    let mut removed: Vec<&str> = r["removed"].as_array().unwrap().iter().map(|s| s["sdkSessionId"].as_str().unwrap()).collect();
    removed.sort();
    assert_eq!(removed, vec![B, C]);
    assert_eq!(e.fake.ids(), vec![D.to_string(), A.to_string()]);
    // Старше 30 дней: только A (D свежий); открытый D пропускается и при совпадении.
    e.fake.live.lock().unwrap().push(live_state("p4", D));
    let r: Value = http.post(&url).json(&json!({ "olderThanDays": 30 })).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["removed"][0]["sdkSessionId"], A);
    assert_eq!(r["removed"].as_array().unwrap().len(), 1);
    let r: Value = http.post(&url).json(&json!({ "olderThanDays": 0 })).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["skipped"][0]["reason"], "открыт сейчас");
    assert_eq!(e.fake.ids(), vec![D.to_string()]);
    // Другой проект — ничего.
    let r: Value = http.post(&url).json(&json!({ "project": "other", "olderThanDays": 0 })).send().await.unwrap().json().await.unwrap();
    assert!(r["removed"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn undo_restores_entry_and_keeps_files() {
    let e = env();
    let base = serve(&e.desk, false).await;
    let http = reqwest::Client::new();
    let r: Value = http.post(format!("{base}/api/claude/sessions/stored/cleanup")).json(&json!({ "ids": [A], "files": true })).send().await.unwrap().json().await.unwrap();
    let token = r["undoToken"].as_str().unwrap().to_string();
    assert_eq!(r["undoMs"], 300);
    assert!(!e.fake.ids().contains(&A.to_string()));
    let r: Value = http.post(format!("{base}/api/claude/sessions/stored/undo")).json(&json!({ "token": token })).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["restored"][0], A);
    // Запись вернулась целиком (с чужим полем), файлы целы и после окна.
    let back = e.fake.stored.lock().unwrap().iter().find(|v| v["sdkSessionId"] == A).cloned().unwrap();
    assert_eq!(back["future"], 7);
    after_window().await;
    assert!(a_transcript(&e).exists());
    // Второй раз — окно закрыто.
    let r = http.post(format!("{base}/api/claude/sessions/stored/undo")).json(&json!({ "token": token })).send().await.unwrap();
    assert_eq!(r.status(), 410);
    // После окна отмена уже не помогает, а файлы удалены.
    let r: Value = http.delete(format!("{base}/api/claude/sessions/stored/{A}?files=1")).send().await.unwrap().json().await.unwrap();
    after_window().await;
    let r = http.post(format!("{base}/api/claude/sessions/stored/undo")).json(&json!({ "token": r["undoToken"] })).send().await.unwrap();
    assert_eq!(r.status(), 410);
    assert!(!a_transcript(&e).exists());
}

#[tokio::test]
async fn resumed_within_window_keeps_files() {
    let e = env();
    let base = serve(&e.desk, false).await;
    let r = reqwest::Client::new().delete(format!("{base}/api/claude/sessions/stored/{A}?files=1")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    // Чат снова открыли, пока шло окно, — файлы не трогаем.
    e.fake.live.lock().unwrap().push(live_state("p9", A));
    after_window().await;
    assert!(a_transcript(&e).exists());
}

#[tokio::test]
async fn phone_deletes_files_too() {
    let e = env();
    let base = serve(&e.desk, true).await;
    let r = reqwest::Client::new().delete(format!("{base}/api/claude/sessions/stored/{A}?files=1")).send().await.unwrap();
    assert_eq!(r.status(), 200);
    after_window().await;
    assert!(!a_transcript(&e).exists());
}
