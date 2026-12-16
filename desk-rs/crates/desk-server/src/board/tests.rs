//! Своя доска: хранение, фазы в одной сессии, очередь, слияние, MCP куратора и агентов.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::claude_api::*;
use crate::Desk;

use super::store::{self, BoardFile, Grant, Task};
use super::{engine, mcp, session, Caller, Role};

// ---------- поддельный бэкенд ----------

#[derive(Default)]
pub(crate) struct Fake {
    /// `active_sessions` отдаёт живые сессии (по умолчанию — пусто, как раньше).
    pub(crate) list_active: Mutex<bool>,
    pub(crate) sessions: Mutex<Vec<SessionState>>,
    pub(crate) created: Mutex<Vec<CreateSession>>,
    pub(crate) sent: Mutex<Vec<(String, String)>>,
    pub(crate) notices: Mutex<Vec<(String, String)>>,
    pub(crate) subs: Mutex<HashMap<String, Vec<tokio::sync::mpsc::UnboundedSender<SessionEvent>>>>,
    /// Сколько «запускается» сессия (worktree, прогрев, процесс CLI у настоящей).
    pub(crate) delay: Mutex<Duration>,
    /// Начало id сессий (по умолчанию «s»): тестам с общими отметками по id (`/compact`) — свой.
    pub(crate) prefix: Mutex<String>,
    /// Сохранённые чаты (`sessions.json`).
    pub(crate) stored: Mutex<Vec<StoredSession>>,
    /// Ответы на карточки разрешения: (сессия, запрос, ответ).
    pub(crate) answers: Mutex<Vec<(String, String, PermissionAnswer)>>,
    /// Лента в снимке `subscribe` (для снимка записей).
    pub(crate) snap: Mutex<Vec<ChatItem>>,
    /// Сообщения целиком (картинки, вложения пузыря): (сессия, сообщение).
    pub(crate) messages: Mutex<Vec<(String, OutgoingMessage)>>,
    /// Идёт очистка контекста (`begin_clear`): сообщения сессии ждут здесь до `end_clear`.
    pub(crate) held: Mutex<HashMap<String, Vec<OutgoingMessage>>>,
    /// Передача дел после очистки — в начало следующего сообщения сессии.
    pub(crate) handoff: Mutex<HashMap<String, String>>,
    /// Ленты прежних разговоров (`load_history`): id разговора CLI → лента.
    pub(crate) history: Mutex<HashMap<String, Vec<ChatItem>>>,
    /// Разговор слишком большой для провайдера (`desk_claude::oversize`): вместо `--resume` — новый,
    /// прежний — `rolled_from`.
    pub(crate) oversize: Mutex<bool>,
}

pub(crate) fn state(id: &str, r: &CreateSession) -> SessionState {
    SessionState {
        id: id.into(),
        sdk_session_id: Some(format!("sdk-{id}")),
        project_id: r.project_id.clone(),
        task_key: r.task_key.clone(),
        coordinator: r.coordinator,
        title: r.title.clone(),
        status: SessionStatus::Idle,
        permission_mode: None,
        model: r.model.clone(),
        cwd: r.setup.cwd.clone(),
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
    pub(crate) fn emit(&self, id: &str, ev: SessionEvent) {
        for tx in self.subs.lock().unwrap().get(id).cloned().unwrap_or_default() {
            let _ = tx.send(ev.clone());
        }
    }
    pub(crate) fn set_status(&self, id: &str, status: SessionStatus) {
        let s = {
            let mut list = self.sessions.lock().unwrap();
            let s = list.iter_mut().find(|s| s.id == id).unwrap();
            s.status = status;
            s.clone()
        };
        self.emit(id, SessionEvent::State { state: s });
    }
    /// Ход агента закончился ответом `text`.
    pub(crate) fn finish_turn(&self, id: &str, text: &str) {
        // Свой id на каждый ход: одинаковый текст двух ходов — два разных ответа (иначе лента
        // задачи считает второй повтором и итогом хода остаётся прежний ответ).
        static TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.set_status(id, SessionStatus::Idle);
        self.emit(id, SessionEvent::Item { item: ChatItem::Assistant { id: format!("a{n}-{text}"), ts: store::now(), text: text.into(), streaming: false, parent_id: None } });
        self.emit(id, SessionEvent::Item { item: ChatItem::Result { id: format!("r{n}-{text}"), ts: store::now(), cost_usd: 0.0, duration_ms: 1.0, turns: 1, is_error: false, text: None, recover: None } });
    }
    /// Контекст разговора сессии (как `usage` последнего ответа).
    pub(crate) fn set_context(&self, id: &str, tokens: u64) {
        if let Some(s) = self.sessions.lock().unwrap().iter_mut().find(|s| s.id == id) {
            s.context_tokens = Some(tokens);
        }
    }
    /// CLI сжал разговор по `/compact`: граница сжатия, итог без ответа модели.
    pub(crate) fn finish_compact(&self, id: &str) {
        let s = {
            let mut list = self.sessions.lock().unwrap();
            let s = list.iter_mut().find(|s| s.id == id).unwrap();
            s.compactions += 1;
            s.context_tokens = Some(8_000);
            s.status = SessionStatus::Idle;
            s.clone()
        };
        self.emit(id, SessionEvent::State { state: s });
        self.emit(id, SessionEvent::Item { item: ChatItem::Result { id: format!("r-compact-{id}"), ts: store::now(), cost_usd: 0.0, duration_ms: 1.0, turns: 1, is_error: false, text: None, recover: None } });
    }
    pub(crate) fn sent_to(&self, id: &str) -> Vec<String> {
        self.sent.lock().unwrap().iter().filter(|(s, _)| s == id).map(|(_, t)| t.clone()).collect()
    }
}

#[async_trait]
impl ClaudeBackend for Fake {
    async fn create_session(&self, r: CreateSession) -> ClaudeResult<SessionState> {
        let delay = *self.delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let prefix = self.prefix.lock().unwrap().clone();
        let id = format!("{}{}", if prefix.is_empty() { "s" } else { prefix.as_str() }, self.created.lock().unwrap().len());
        let mut s = state(&id, &r);
        if *self.oversize.lock().unwrap() {
            s.rolled_from = r.resume.clone();
        }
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
        let items = self.snap.lock().unwrap().clone();
        tx.send(SessionEvent::Snapshot { state: s, items, older: 0 }).unwrap();
        self.subs.lock().unwrap().entry(id.into()).or_default().push(tx);
        Ok(rx)
    }
    async fn send(&self, id: &str, mut m: OutgoingMessage) -> ClaudeResult<()> {
        if self.session(id).is_none() {
            return Err(ClaudeError::SessionNotFound);
        }
        if let Some(q) = self.held.lock().unwrap().get_mut(id) {
            q.push(m);
            return Ok(());
        }
        if let Some(h) = self.handoff.lock().unwrap().remove(id) {
            m.prompt = format!("{h}\n\n{}", m.prompt);
        }
        self.messages.lock().unwrap().push((id.into(), m.clone()));
        self.sent.lock().unwrap().push((id.into(), m.prompt));
        Ok(())
    }
    async fn begin_clear(&self, id: &str) -> ClaudeResult<()> {
        self.held.lock().unwrap().entry(id.into()).or_default();
        Ok(())
    }
    async fn clear_context(&self, id: &str) -> ClaudeResult<()> {
        self.sent.lock().unwrap().push((id.into(), "/clear".into()));
        Ok(())
    }
    async fn end_clear(&self, id: &str, handoff: Option<String>) -> ClaudeResult<()> {
        let queued = self.held.lock().unwrap().remove(id).unwrap_or_default();
        if let Some(h) = handoff {
            self.handoff.lock().unwrap().insert(id.into(), h);
        }
        for m in queued {
            self.send(id, m).await?;
        }
        Ok(())
    }
    async fn answer(&self, id: &str, request_id: &str, a: PermissionAnswer) -> ClaudeResult<()> {
        self.answers.lock().unwrap().push((id.into(), request_id.into(), a));
        Ok(())
    }
    async fn interrupt(&self, _: &str) -> ClaudeResult<()> {
        Ok(())
    }
    async fn set_mode(&self, _: &str, _: PermissionMode) -> ClaudeResult<()> {
        Ok(())
    }
    async fn set_model(&self, id: &str, model: Option<String>) -> ClaudeResult<()> {
        if let Some(s) = self.sessions.lock().unwrap().iter_mut().find(|s| s.id == id) {
            s.model = model;
        }
        Ok(())
    }
    async fn post_notice(&self, id: &str, text: &str) -> ClaudeResult<()> {
        self.notices.lock().unwrap().push((id.into(), text.into()));
        Ok(())
    }
    async fn close_session(&self, id: &str) {
        if let Some(s) = self.sessions.lock().unwrap().iter_mut().find(|s| s.id == id) {
            s.status = SessionStatus::Closed;
        }
    }
    async fn close_all(&self) {}
    fn active_sessions(&self, p: Option<&str>, _: TaskFilter<'_>) -> Vec<SessionState> {
        if !*self.list_active.lock().unwrap() {
            return vec![];
        }
        self.sessions.lock().unwrap().iter().filter(|s| p.is_none_or(|p| s.project_id == p) && !matches!(s.status, SessionStatus::Closed | SessionStatus::Error)).cloned().collect()
    }
    async fn load_history(&self, sdk: &str, _: &str) -> ClaudeResult<Vec<ChatItem>> {
        Ok(self.history.lock().unwrap().get(sdk).cloned().unwrap_or_default())
    }
    fn stored_sessions(&self, p: &str, k: Option<&str>) -> Vec<StoredSession> {
        self.stored.lock().unwrap().iter().filter(|s| s.project_id == p && s.task_key.as_deref() == k).cloned().collect()
    }
    fn find_stored_session(&self, id: &str) -> Option<StoredSession> {
        self.stored.lock().unwrap().iter().find(|s| s.sdk_session_id == id).cloned()
    }
    fn all_stored_sessions(&self) -> Vec<StoredSession> {
        self.stored.lock().unwrap().clone()
    }
    fn take_stored_sessions(&self, ids: &[String]) -> Vec<Value> {
        let mut st = self.stored.lock().unwrap();
        let (gone, keep): (Vec<StoredSession>, Vec<StoredSession>) = st.drain(..).partition(|s| ids.contains(&s.sdk_session_id));
        *st = keep;
        gone.iter().filter_map(|s| serde_json::to_value(s).ok()).collect()
    }
    fn stored_session_count(&self, _: &str, _: &str) -> usize {
        0
    }
}

// ---------- окружение ----------

fn git(dir: &Path, args: &[&str]) -> String {
    let out = desk_claude::command::std_command("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

pub(crate) struct Env {
    pub(crate) _tmp: tempfile::TempDir,
    pub(crate) desk: Arc<Desk>,
    pub(crate) fake: Arc<Fake>,
    pub(crate) repo: PathBuf,
}

pub(crate) fn env_with(git_policy: &str, max_parallel: u64) -> Env {
    env_cfg(git_policy, max_parallel, json!({}))
}

pub(crate) fn env_cfg(git_policy: &str, max_parallel: u64, claude: Value) -> Env {
    env_full(git_policy, max_parallel, claude, json!({}))
}

/// Автопуть включён (по умолчанию в тестах выключен, чтобы шаги проверялись по одному).
fn env_auto(git_policy: &str) -> Env {
    env_board(git_policy, 3, json!({}), json!({}), json!({ "autoComplete": true, "autoMergeRetries": 1, "notifyDone": false }))
}

/// `project` — добавочные поля проекта `mega` (`github`, `notesDir`…).
pub(crate) fn env_full(git_policy: &str, max_parallel: u64, claude: Value, project: Value) -> Env {
    env_board(git_policy, max_parallel, claude, project, json!({ "autoComplete": false }))
}

pub(crate) fn env_board(git_policy: &str, max_parallel: u64, claude: Value, project: Value, board: Value) -> Env {
    env_conf(git_policy, max_parallel, claude, project, board, json!({}))
}

/// `top` — добавочные ключи верхнего уровня конфига (`mcp`, `security`…).
pub(crate) fn env_conf(git_policy: &str, max_parallel: u64, claude: Value, project: Value, board: Value, top: Value) -> Env {
    // Слияние делает коммит: автор — из окружения (git config не трогаем).
    for (k, v) in [("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")] {
        std::env::set_var(k, v);
    }
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    std::fs::create_dir_all(tmp.path().join(".cli-proxy-api")).unwrap();
    std::fs::write(tmp.path().join(".cli-proxy-api/keys.env"), "CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL=http://127.0.0.1:9\n").unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let config = json!({
        "router": { "enabled": false },
        "board": { "engine": "native", "maxParallel": max_parallel },
        "claude": claude,
        "projects": [{ "id": "mega", "name": "Mega", "repos": [repo], "git": git_policy, "claude": { "cwd": repo } }]
    });
    let mut config = config;
    if let (Some(b), Some(extra)) = (config["board"].as_object_mut(), board.as_object()) {
        for (k, v) in extra {
            b.insert(k.clone(), v.clone());
        }
    }
    if let (Some(c), Some(extra)) = (config.as_object_mut(), top.as_object()) {
        for (k, v) in extra {
            c.insert(k.clone(), v.clone());
        }
    }
    if let (Some(p), Some(extra)) = (config["projects"][0].as_object_mut(), project.as_object()) {
        for (k, v) in extra {
            p.insert(k.clone(), v.clone());
        }
    }
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(env));
    let fake = Arc::new(Fake::default());
    desk.set_claude(fake.clone());
    Env { _tmp: tmp, desk, fake, repo }
}

/// Дать фоновым задачам доски доработать. 400 мс, а не 120: под нагрузкой машины (load ~30 от
/// параллельных задач панели) 120 мс не хватало, и полный прогон каждый раз ронял случайный тест доски.
pub(crate) async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
}

pub(crate) fn new_task(title: &str) -> engine::NewTask {
    engine::NewTask { title: title.into(), description: format!("сделать {title}"), ..Default::default() }
}

pub(crate) fn task(e: &Env, id: &str) -> Task {
    e.desk.board.task("mega", id).unwrap()
}

// ---------- хранение ----------

#[test]
fn store_roundtrip_grants_and_slug() {
    let tmp = tempfile::tempdir().unwrap();
    let mut b = BoardFile::default();
    b.tasks.push(Task { id: "a".into(), status: "done".into(), ..Task::default() });
    b.tasks.push(Task { id: "b".into(), status: "backlog".into(), deps: vec!["a".into(), "gone".into()], ..Task::default() });
    b.tasks.push(Task { id: "c".into(), status: "backlog".into(), deps: vec!["b".into()], ..Task::default() });
    b.grants.push(Grant { a: "a".into(), b: "*".into(), mode: "read".into() });
    b.grants.push(Grant { a: "b".into(), b: "c".into(), mode: "message".into() });
    b.ensure_numbers();
    store::save(tmp.path(), "mega", &b).unwrap();
    let back = store::load(tmp.path(), "mega");
    assert_eq!(back, b);
    assert!(back.deps_done(back.task("b").unwrap()), "удалённая зависимость не держит");
    assert!(!back.deps_done(back.task("c").unwrap()));
    assert!(back.may_talk("c", "b", "message") && back.may_talk("b", "c", "read"));
    assert!(back.may_talk("c", "a", "read") && !back.may_talk("c", "a", "message"));
    assert!(!back.may_talk("a", "x", "message"));
    assert_eq!(back.peers("b").get("c").map(String::as_str), Some("message"));
    assert_eq!(store::slug("Починить лог: v2!"), "pochinit-log-v2");
    assert_eq!(store::slug("???"), "task");
    // Битый файл не роняет доску: пустая и копия в .bad.
    std::fs::write(store::file_path(tmp.path(), "x"), "{").unwrap();
    assert_eq!(store::load(tmp.path(), "x"), BoardFile::default());
    assert!(store::file_path(tmp.path(), "x").with_extension("json.bad").exists());
}

/// Собеседники всех задач одним проходом — те же, что `peers` по каждой задаче.
#[test]
fn peers_all_matches_peers() {
    let mut b = BoardFile::default();
    for id in ["a", "b", "c", "d", "e"] {
        b.tasks.push(Task { id: id.into(), ..Task::default() });
    }
    for (a, to, mode) in [("a", "*", "read"), ("b", "c", "message"), ("c", "b", "read"), ("d", "*", "message"), ("e", "gone", "message"), ("a", "a", "message"), ("e", "c", "read")] {
        b.grants.push(Grant { a: a.into(), b: to.into(), mode: mode.into() });
    }
    let all = b.peers_all();
    assert_eq!(all.len(), b.tasks.len());
    for t in &b.tasks {
        assert_eq!(all[t.id.as_str()], b.peers(&t.id), "{}", t.id);
    }
    assert_eq!(all["a"].get("d").map(String::as_str), Some("message"), "доступ «со всеми» на сообщения сильнее чтения");
}

/// `update_task`, который ничего не изменил, не трогает `updatedAt` и не переписывает файл доски.
#[test]
fn update_task_noop_keeps_board_file() {
    let tmp = tempfile::tempdir().unwrap();
    let board = super::Board::new(tmp.path());
    board.update("p", |b| b.tasks.push(Task { id: "a".into(), phase_status: Some("working".into()), updated_at: "2020-01-01T00:00:00Z".into(), ..Task::default() })).unwrap();
    assert!(board.flush(std::time::Duration::from_secs(10)));
    let path = store::file_path(tmp.path(), "p");
    std::fs::remove_file(&path).unwrap();
    let r = board
        .update_task("p", "a", |t| {
            if t.phase_status.as_deref() != Some("working") {
                t.phase_status = Some("working".into());
            }
            7
        })
        .unwrap();
    assert_eq!(r, 7);
    assert_eq!(board.task("p", "a").unwrap().updated_at, "2020-01-01T00:00:00Z");
    assert!(!path.exists(), "без изменений доска не пишется");
    board.update_task("p", "a", |t| t.phase_status = Some("ready".into())).unwrap();
    assert_ne!(board.task("p", "a").unwrap().updated_at, "2020-01-01T00:00:00Z");
    assert!(board.flush(std::time::Duration::from_secs(10)));
    assert_eq!(store::load(tmp.path(), "p").task("a").unwrap().phase_status.as_deref(), Some("ready"));
    assert!(board.update_task("p", "zz", |_| ()).is_err());
}

#[test]
fn config_defaults() {
    let home = Path::new("/h");
    let c = super::BoardConfig::from_config(&json!(null), &json!(null), home);
    assert_eq!((c.max_parallel, c.effort.as_str(), c.default_model.as_str()), (3, "high", "opus"));
    let c = super::BoardConfig::from_config(
        &json!({ "engine": "native", "maxParallel": 2, "phasePrompts": { "planning": "план!" }, "warmup": { "mega": { "copy": [".godot"], "env": { "CARGO_TARGET_DIR": "~/t" } } } }),
        &json!({ "effort": "max" }),
        home,
    );
    assert_eq!(c.max_parallel, 2);
    assert_eq!(c.prompts.planning, "план!");
    assert_eq!(c.effort, "max");
    assert_eq!(c.warmup["mega"].copy, vec![".godot"]);
    assert_eq!(c.warmup["mega"].env, vec![("CARGO_TARGET_DIR".to_string(), "/h/t".to_string())]);
}

// ---------- фазы, очередь, слияние ----------

#[tokio::test]
async fn phases_share_one_session_and_queue_respects_max_parallel() {
    let e = env_with("merge", 1);
    let d = &e.desk;
    let a = engine::create_task(d, "mega", new_task("Первая")).await.unwrap();
    let b = engine::create_task(d, "mega", new_task("Вторая")).await.unwrap();
    let r = engine::move_task(d, "mega", &a.id, "move_to_planning", true).await.unwrap();
    assert_eq!(r["queued"], false);
    let t = task(&e, &a.id);
    let wt = PathBuf::from(t.worktree.clone().unwrap());
    assert!(wt.join("a.txt").exists(), "worktree задачи");
    assert!(t.branch.as_deref().unwrap().starts_with(&format!("task/{}-", a.id)));
    assert_eq!(t.base_branch.as_deref(), Some("main"));
    assert!(!wt.starts_with(&e.repo), "worktree вне дерева репозитория: {}", wt.display());
    assert!(git(&e.repo, &["status", "--porcelain"]).is_empty(), "основное дерево чистое");
    {
        let created = e.fake.created.lock().unwrap();
        assert_eq!(created.len(), 1);
        let c = &created[0];
        assert_eq!(c.setup.cwd, wt.to_string_lossy());
        assert_eq!(c.task_key.as_deref(), Some(format!("board:{}", a.id).as_str()));
        assert_eq!(c.model.as_deref(), Some("opus"), "модель задаётся явно");
        assert_eq!(c.setup.effort.as_deref(), Some("high"));
        assert!(c.setup.append.contains("Первая") && c.setup.append.contains("ПРОГРЕСС"));
        assert!(!c.setup.append.contains("agtx"));
        assert!(c.setup.allowed_tools.iter().any(|t| t == "mcp__slvs"));
        // Политика merge: свою ветку агент пушит сам (общий `git push*` в запретах рубил бы и это),
        // force-push и push в main/базу — нельзя.
        assert!(!c.setup.disallowed_tools.iter().any(|t| t == "Bash(git push*)"));
        assert!(c.setup.disallowed_tools.iter().any(|t| t == "Bash(git push --force*)"));
        assert!(c.setup.disallowed_tools.iter().any(|t| t == "Bash(git push * main)") && c.setup.disallowed_tools.iter().any(|t| t == "Bash(git push *:main)"));
        assert!(c.setup.trusted_roots.contains(&wt.to_string_lossy().into_owned()));
        let mcp: Value = serde_json::from_str(&std::fs::read_to_string(c.setup.mcp_configs.last().unwrap()).unwrap()).unwrap();
        assert_eq!(mcp["mcpServers"]["slvs"]["type"], "http");
        // Агент задачи тоже получает поиск в интернете.
        assert!(c.setup.mcp_configs.iter().any(|f| f.ends_with("web.json")) && c.setup.allowed_tools.iter().any(|t| t == "mcp__web__web_search"));
    }
    assert!(e.fake.sent_to("s0")[0].contains("Phase Planning"));
    assert_eq!(task(&e, &a.id).phase_status.as_deref(), Some("working"));

    // Второй агент ждёт места.
    let r = engine::move_task(d, "mega", &b.id, "move_to_planning", true).await.unwrap();
    assert_eq!(r["queued"], true);
    assert_eq!(task(&e, &b.id).phase_status.as_deref(), Some("queued"));
    assert_eq!(e.fake.created.lock().unwrap().len(), 1);

    // Ход первого закончился: фаза готова, место освободилось — второй стартует сам.
    settle().await;
    e.fake.set_status("s0", SessionStatus::Running);
    e.fake.finish_turn("s0", "План: 1) …\nПРОГРЕСС: 20% — план готов");
    settle().await;
    let t = task(&e, &a.id);
    assert_eq!(t.phase_status.as_deref(), Some("ready"));
    assert!(t.last_report.unwrap().contains("План"));
    assert_eq!(task(&e, &b.id).phase_status.as_deref(), Some("working"));
    assert_eq!(e.fake.created.lock().unwrap().len(), 2);
    let p = engine::progress(d, "mega");
    assert_eq!(p[&a.id].self_estimate.as_ref().map(|s| s.percent), Some(20));
    // Куратора ещё нет: заметка — во входящих.
    assert!(d.board.get("mega").curator.inbox.iter().any(|n| n.text.contains("ход закончен")));

    // Running и Review — в ту же сессию, без новой.
    e.fake.finish_turn("s1", "второй готов");
    settle().await;
    engine::move_task(d, "mega", &a.id, "move_to_running", true).await.unwrap();
    e.fake.finish_turn("s0", "сделал");
    settle().await;
    engine::move_task(d, "mega", &a.id, "move_to_review", true).await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap().len(), 2);
    let sent = e.fake.sent_to("s0");
    assert!(sent[1].contains("Phase Running") && sent[2].contains("Phase Review"), "{sent:?}");
    assert_eq!(task(&e, &a.id).status, "review");

    // Агент закоммитил в ветку — «Влить и в Done»: слияние --no-ff, worktree убран, ветка осталась.
    std::fs::write(wt.join("b.txt"), "b\n").unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "b"]);
    e.fake.finish_turn("s0", "проверил");
    settle().await;
    let r = engine::move_task(d, "mega", &a.id, "move_to_done_and_merge", true).await.unwrap();
    assert_eq!(r["merged"], true);
    assert!(e.repo.join("b.txt").exists());
    assert!(git(&e.repo, &["log", "-1", "--format=%s"]).contains(&a.id));
    assert!(!wt.exists());
    let branch = task(&e, &a.id).branch.unwrap();
    assert!(!git(&e.repo, &["branch", "--list", &branch]).is_empty());
    assert_eq!(task(&e, &a.id).status, "done");
    assert_eq!(e.fake.session("s0").unwrap().status, SessionStatus::Closed);
}

#[tokio::test]
async fn deps_hold_task_until_done_and_ask_policy_refuses_merge() {
    let e = env_with("ask", 3);
    let d = &e.desk;
    let a = engine::create_task(d, "mega", new_task("База")).await.unwrap();
    let mut n = new_task("Надстройка");
    n.deps = vec![a.id.clone()];
    let b = engine::create_task(d, "mega", n).await.unwrap();
    assert!(engine::create_task(d, "mega", engine::NewTask { deps: vec!["nope".into()], ..new_task("x") }).await.is_err());
    let r = engine::move_task(d, "mega", &b.id, "move_to_running", true).await.unwrap();
    assert_eq!(r["queued"], true);
    assert!(e.fake.created.lock().unwrap().is_empty());
    engine::move_task(d, "mega", &a.id, "move_to_running", true).await.unwrap();
    // Политика ask: панель не вливает.
    let err = engine::move_task(d, "mega", &a.id, "move_to_done_and_merge", true).await.unwrap_err();
    assert!(format!("{err:#}").contains("ask"), "{err:#}");
    assert_eq!(task(&e, &a.id).status, "running");
    // В Done без слияния — зависимость выполнена, вторая стартует.
    engine::move_task(d, "mega", &a.id, "move_to_done", true).await.unwrap();
    for _ in 0..40 {
        settle().await;
        if !e.fake.sent_to("s1").is_empty() {
            break;
        }
    }
    assert_eq!(task(&e, &b.id).phase_status.as_deref(), Some("working"));
    assert!(e.fake.sent_to("s1")[0].contains("Phase Running"));
}

#[tokio::test]
async fn send_to_queued_task_waits_for_its_slot() {
    let e = env_with("merge", 1);
    let d = &e.desk;
    let a = engine::create_task(d, "mega", new_task("Первая")).await.unwrap();
    let b = engine::create_task(d, "mega", new_task("Вторая")).await.unwrap();
    engine::move_task(d, "mega", &a.id, "move_to_planning", true).await.unwrap();
    assert_eq!(engine::move_task(d, "mega", &b.id, "move_to_planning", true).await.unwrap()["queued"], true);
    // Сообщение задаче в очереди: ни сессии, ни места сверх maxParallel.
    let r = engine::send_to_task(d, "mega", &b.id, "учти вот что", &[], "curator").await.unwrap();
    assert_eq!(r["delivered"], "on_start");
    assert_eq!(e.fake.created.lock().unwrap().len(), 1);
    let t = task(&e, &b.id);
    assert_eq!(t.phase_status.as_deref(), Some("queued"));
    assert_eq!(t.pending_phase.as_deref(), Some("planning"));
    assert_eq!(super::schedule::running_used(&d.board.get("mega")), 1);
    // Место освободилось — очередь запускает вторую, сообщение приходит с сообщением фазы.
    settle().await;
    e.fake.set_status("s0", SessionStatus::Running);
    e.fake.finish_turn("s0", "План готов");
    settle().await;
    assert_eq!(task(&e, &b.id).phase_status.as_deref(), Some("working"));
    let first = e.fake.sent_to("s1");
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].contains("Phase Planning") && first[0].contains("[куратор] учти вот что"), "{first:?}");
    assert!(task(&e, &b.id).held_messages.is_empty());
}

#[tokio::test]
async fn send_while_busy_queues_and_owner_message_reaches_curator() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let a = engine::create_task(d, "mega", new_task("Одна")).await.unwrap();
    engine::move_task(d, "mega", &a.id, "move_to_running", true).await.unwrap();
    e.fake.set_status("s0", SessionStatus::Running);
    let r = engine::send_to_task(d, "mega", &a.id, "ещё вот что", &[], "curator").await.unwrap();
    assert_eq!(r["delivered"], "queued");
    // В начале — план агента (блок приоритета), дальше само сообщение.
    let last = e.fake.sent_to("s0").last().cloned().unwrap();
    assert!(last.starts_with(super::memory::PLAN_OPEN) && last.ends_with("[куратор] ещё вот что"), "{last}");
    // Куратор есть: заметки владельца — в его ленту, без хода.
    let cur = session::ensure_curator(d, "mega", None).await.unwrap();
    assert!(cur.coordinator);
    let created = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(created.setup.append.contains("You are the curator of project Mega"));
    assert_eq!(created.model.as_deref(), Some("opus"));
    engine::mirror_owner(d, "mega", &a.id, "сделай по-другому").await;
    assert!(e.fake.notices.lock().unwrap().iter().any(|(s, t)| *s == cur.id && t.contains("владелец написал агенту")));
    // Ход агента кончился — куратор просыпается сообщением.
    settle().await;
    e.fake.finish_turn("s0", "готово");
    settle().await;
    assert!(e.fake.sent_to(&cur.id).iter().any(|t| t.contains("ход закончен") && t.contains("готово")));
    // Второй вызов не плодит кураторов.
    assert_eq!(session::ensure_curator(d, "mega", None).await.unwrap().id, cur.id);
}

// ---------- MCP ----------

async fn call(d: &Arc<Desk>, who: &Caller, name: &str, args: Value) -> anyhow::Result<Value> {
    mcp::call(d, who, name, &args).await
}

#[tokio::test]
async fn mcp_curator_and_peer_permissions() {
    let e = env_with("merge", 5);
    let d = &e.desk;
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    // Файл владельца из чата куратора → копия задаче.
    let up = crate::uploads::ensure_uploads_dir(&d.paths.data_dir, "mega").unwrap();
    std::fs::write(up.join("spec.md"), "спека").unwrap();
    let r = call(d, &curator, "create_task", json!({ "title": "А", "description": "x", "attachments": [up.join("spec.md")], "start": "planning" })).await.unwrap();
    let a = r["id"].as_str().unwrap().to_string();
    let copied = r["files"][0].as_str().unwrap().to_string();
    assert!(copied.contains(&format!("board/{a}/spec.md")) && Path::new(&copied).exists());
    assert_eq!(r["started"]["status"], "planning");
    assert!(e.fake.created.lock().unwrap()[0].setup.append.contains(&copied));
    // Файлы вне проекта (и не из /tmp) не передаются; временная папка теста сама под /tmp.
    let outside = "/etc/passwd";
    assert!(call(d, &curator, "create_task", json!({ "title": "Б", "attachments": [outside] })).await.is_err());
    let b = call(d, &curator, "create_task", json!({ "title": "Б" })).await.unwrap()["id"].as_str().unwrap().to_string();
    call(d, &curator, "start_task", json!({ "task_id": b })).await.unwrap();
    let list = call(d, &curator, "list_tasks", json!({ "verbose": true })).await.unwrap();
    assert_eq!(list["tasks"].as_array().unwrap().len(), 2);

    let agent_a = Caller { project: "mega".into(), role: Role::Task(a.clone()), chat: None };
    // Агенту — только свои инструменты.
    assert!(call(d, &agent_a, "create_task", json!({ "title": "x" })).await.is_err());
    // Без разрешения куратора — нельзя.
    assert!(format!("{:#}", call(d, &agent_a, "message_peer", json!({ "task_id": b, "text": "привет" })).await.unwrap_err()).contains("не разрешал"));
    assert!(call(d, &agent_a, "read_peer_output", json!({ "task_id": b })).await.is_err());
    assert_eq!(call(d, &agent_a, "list_peers", json!({})).await.unwrap()["peers"].as_array().unwrap().len(), 0);
    call(d, &curator, "allow_talk", json!({ "task_a": a, "task_b": b, "mode": "message" })).await.unwrap();
    assert_eq!(call(d, &agent_a, "list_peers", json!({})).await.unwrap()["peers"][0]["id"], b.as_str());
    let r = call(d, &agent_a, "message_peer", json!({ "task_id": b, "text": "привет", "files": [copied] })).await.unwrap();
    assert!(Path::new(r["files"][0].as_str().unwrap()).starts_with(engine::task_files_dir(d, "mega", &b)));
    assert!(e.fake.sent_to("s1").last().unwrap().contains(&format!("[агент задачи {a}] привет")));
    assert!(task(&e, &a).history.iter().any(|h| h.kind == "peer"));
    assert!(d.board.get("mega").curator.inbox.iter().any(|n| n.text.contains("→")), "трафик виден куратору");
    call(d, &agent_a, "read_peer_output", json!({ "task_id": b })).await.unwrap();
    // Пинг-понг упирается в предел.
    let mut err = None;
    for _ in 0..10 {
        if let Err(x) = call(d, &agent_a, "message_peer", json!({ "task_id": b, "text": "ещё" })).await {
            err = Some(format!("{x:#}"));
            break;
        }
    }
    assert!(err.unwrap().contains("Слишком много"));
    // Снятое разрешение снова закрывает.
    call(d, &curator, "allow_talk", json!({ "task_a": b, "task_b": a, "revoke": true })).await.unwrap();
    assert!(call(d, &agent_a, "read_peer_output", json!({ "task_id": b })).await.is_err());
}

#[tokio::test]
async fn ask_curator_waits_for_answer() {
    let e = env_with("merge", 5);
    let d = e.desk.clone();
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let a = call(&d, &curator, "create_task", json!({ "title": "А", "start": "running" })).await.unwrap()["id"].as_str().unwrap().to_string();
    let agent = Caller { project: "mega".into(), role: Role::Task(a.clone()), chat: None };
    let d2 = d.clone();
    let asking = tokio::spawn(async move { mcp::call(&d2, &agent, "ask_curator", &json!({ "text": "какой порт?", "wait_secs": 5 })).await });
    settle().await;
    assert!(d.board.get("mega").curator.inbox.iter().any(|n| n.text.contains("какой порт?")));
    let r = call(&d, &curator, "send_to_task", json!({ "task_id": a, "message": "8080" })).await.unwrap();
    assert_eq!(r["delivered"], "answer");
    assert_eq!(asking.await.unwrap().unwrap()["answer"], "8080");
    // Без ожидания — ответ придёт сообщением.
    let agent = Caller { project: "mega".into(), role: Role::Task(a.clone()), chat: None };
    assert!(call(&d, &agent, "ask_curator", json!({ "text": "ещё?" })).await.unwrap()["answer"].is_null());
    call(&d, &curator, "send_to_task", json!({ "task_id": a, "message": "да" })).await.unwrap();
    assert!(e.fake.sent_to("s0").last().unwrap().contains("[куратор] да"));
}

#[tokio::test]
async fn mcp_http_requires_token_and_local() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let token = d.board.issue_token(Caller { project: "mega".into(), role: Role::Curator, chat: None });
    let app = crate::app::router(d.clone()).layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    let http = reqwest::Client::new();
    let url = format!("http://{addr}/mcp/board");
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } });
    let r = http.post(&url).json(&init).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let r: Value = http.post(&url).bearer_auth(&token).json(&init).send().await.unwrap().json().await.unwrap();
    assert_eq!(r["result"]["serverInfo"]["name"], "slvs");
    let r = http.post(&url).bearer_auth(&token).json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).send().await.unwrap();
    assert_eq!(r.status(), 202);
    let r: Value = http.post(&url).bearer_auth(&token).json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).send().await.unwrap().json().await.unwrap();
    let names: Vec<&str> = r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"create_task") && names.contains(&"allow_talk") && !names.contains(&"ask_curator"));
    let r: Value = http
        .post(&url)
        .bearer_auth(&token)
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "create_task", "arguments": { "title": "по HTTP" } } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["result"]["isError"], false, "{r}");
    // Доска в форме agtx для фронта.
    let board: Value = http.get(format!("http://{addr}/api/p/mega/board")).send().await.unwrap().json().await.unwrap();
    assert_eq!(board["engine"], "native");
    assert_eq!(board["tasks"][0]["title"], "по HTTP");
    assert_eq!(board["tasks"][0]["status"], "backlog");
    assert_eq!(board["connected"], true);
    // С удалённого входа MCP закрыт.
    let remote = crate::app::router(d.clone()).layer(axum::Extension(crate::app::Remote(true)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, remote.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    let r = http.post(format!("http://{addr}/mcp/board")).bearer_auth(&token).json(&init).send().await.unwrap();
    assert_eq!(r.status(), 403);
}

/// Старые задачи проекта со своей доской: открытые баги и заметки — на доску один раз, в списке
/// задач их строк больше нет; закрытые не переносятся; файлы владельца не меняются.
#[tokio::test]
async fn migrate_imports_bugs_and_notes_once() {
    let src = tempfile::tempdir().unwrap();
    let vault = src.path().join("vault");
    let notes = vault.join("P/задачи");
    let bugs_file = src.path().join("BUGS.md");
    let registry = "| # | Дата | Что сломано | Где | Кто нашёл | Статус | Коммит |\n|---|---|---|---|---|---|---|\n\
| 1 | 2026-01-01 | Падает вход | auth | я | новый | |\n\
| 2 | 2026-01-02 | Старое | api | я | исправлен | abc |\n\
| 3 | 2026-01-03 | Полуготово | web | я | частично исправлен | |\n";
    let e = env_conf(
        "merge",
        3,
        json!({}),
        json!({ "bugsFile": bugs_file, "notesDir": "P/задачи" }),
        json!({ "autoComplete": false }),
        json!({ "vaultPath": vault }),
    );
    // Реестра или папки заметок нет (хранилище не смонтировано) — ошибка и флаг не ставится.
    let project = e.desk.config().project("mega").unwrap().clone();
    std::fs::create_dir_all(&notes).unwrap();
    let err = super::migrate::import_legacy(&e.desk, &project).unwrap_err().to_string();
    assert!(err.contains("нет реестра багов"), "{err}");
    std::fs::write(&bugs_file, registry).unwrap();
    std::fs::remove_dir(&notes).unwrap();
    let err = super::migrate::import_legacy(&e.desk, &project).unwrap_err().to_string();
    assert!(err.contains("нет папки заметок"), "{err}");
    assert!(!e.desk.board.get("mega").imported_legacy && e.desk.board.get("mega").tasks.is_empty());
    std::fs::create_dir_all(&notes).unwrap();
    let existing = engine::create_task(&e.desk, "mega", new_task("уже на доске")).await.unwrap();
    std::fs::write(notes.join("Открытая.md"), "---\nstatus: идея\n---\n# Открытая\n\nСделать экспорт.\n").unwrap();
    std::fs::write(notes.join("Готовая.md"), "---\nstatus: готово\n---\n# Готовая\n").unwrap();
    std::fs::write(notes.join("К багу.md"), "---\nbug: 1\n---\n# К багу\n").unwrap();
    std::fs::write(notes.join("При задаче.md"), format!("---\nboard: {}\n---\n# При задаче\n", existing.id)).unwrap();

    assert_eq!(super::migrate::import_legacy(&e.desk, &project).unwrap(), 3, "баг 1, баг 3, заметка «Открытая»");
    // Повтор (перезапуск) дублей не даёт, даже если в реестре появились новые строки.
    std::fs::write(&bugs_file, format!("{registry}| 4 | 2026-01-04 | Новый | x | я | новый | |\n")).unwrap();
    assert_eq!(super::migrate::import_legacy(&e.desk, &project).unwrap(), 0, "один раз");
    super::migrate::import_legacy_all(&e.desk);
    let b = e.desk.board.get("mega");
    assert_eq!(b.tasks.len(), 4);
    assert!(b.imported_legacy);
    let bug1 = b.tasks.iter().find(|t| t.title == "Баг №1: Падает вход").unwrap();
    assert_eq!((bug1.status.as_str(), bug1.phase_status.as_deref(), bug1.source.as_str()), ("backlog", None, "import"));
    assert!(bug1.description.contains("Где: auth") && bug1.description.contains("баг №1") && bug1.description.contains("К багу.md"), "{}", bug1.description);
    assert!(b.tasks.iter().any(|t| t.title == "Баг №3: Полуготово"));
    let note = b.tasks.iter().find(|t| t.title == "Открытая").unwrap();
    assert!(note.description.contains("Сделать экспорт.") && note.description.contains("Открытая.md"), "{}", note.description);
    assert!(!b.tasks.iter().any(|t| t.title.contains("Старое") || t.title == "Готовая" || t.title == "При задаче"));
    assert_eq!(std::fs::read_to_string(&bugs_file).unwrap().lines().count(), 6, "реестр не тронут");

    // Список «Задачи»: только задачи доски, без строк bug:/note:; заметка задачи доски — при ней.
    let page = crate::work_tasks::get_work_tasks(&e.desk, &project, false).await.unwrap();
    let keys: Vec<&str> = page.tasks.iter().map(|t| t.key.as_str()).collect();
    assert_eq!(page.tasks.len(), 4, "{keys:?}");
    assert!(page.tasks.iter().all(|t| t.board.is_some()), "{keys:?}");
    let with_note = page.tasks.iter().find(|t| t.board.as_ref().is_some_and(|m| m.id == existing.id)).unwrap();
    assert_eq!(with_note.note.as_ref().map(|n| n.title.as_str()), Some("При задаче"));
    assert_eq!(e.desk.board.get("mega").tasks.len(), 4);

    // Старый файл доски без нового поля читается: переноса ещё не было.
    let old: BoardFile = serde_json::from_value(json!({ "tasks": [], "importedAgtx": true, "lastNumber": 3 })).unwrap();
    assert!(old.imported_agtx && !old.imported_legacy);
}

#[tokio::test]
async fn migrate_imports_agtx_tasks_once() {
    let e = env_with("merge", 3);
    let t = |id: &str, status: &str| crate::types::AgtxTask { id: id.into(), title: format!("t{id}"), status: status.into(), deps_satisfied: true, ..Default::default() };
    let boards = vec![super::migrate::AgtxBoard { repo: None, origin: "mega".into(), tasks: vec![t("1", "backlog"), t("2", "running"), t("3", "done")] }];
    assert_eq!(super::migrate::import(&e.desk, "mega", &boards).unwrap(), 3);
    assert_eq!(super::migrate::import(&e.desk, "mega", &boards).unwrap(), 0, "один раз");
    let b = e.desk.board.get("mega");
    let by = |s: &str| b.tasks.iter().find(|x| x.title == s).unwrap();
    assert!(by("t1").agtx.is_none());
    assert_eq!(by("t2").agtx.as_ref().unwrap().task_id, "2");
    assert!(by("t3").agtx.is_none());
    // Начатую в agtx не двигаем.
    assert!(engine::move_task(&e.desk, "mega", &by("t2").id, "move_to_review", true).await.is_err());
    // Разбор ответа agtx: поля get_task перекрывают поля списка.
    let x = super::migrate::to_task(
        &serde_json::json!({ "id": "4", "title": "T", "status": "running", "branch_name": "old" }),
        Some(&serde_json::json!({ "branch_name": "feat/x", "pr_number": 7, "worktree_path": "/w" })),
    );
    assert_eq!((x.branch.as_deref(), x.pr_number, x.worktree_path.as_deref(), x.status.as_str()), (Some("feat/x"), Some(7), Some("/w"), "running"));
}

/// Настоящий менеджер сессий и поддельный `claude`: аргументы запуска агента и ход фазы.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_session_manager_with_fake_cli() {
    let exe = std::env::current_exe().unwrap();
    let fake = exe.parent().and_then(|d| d.parent()).map(|d| d.join("fake-claude")).filter(|p| p.exists());
    let Some(fake) = fake else {
        eprintln!("fake-claude не собран (cargo test --workspace) — пропуск");
        return;
    };
    let e = env_cfg("merge", 3, json!({ "executable": fake }));
    let log = e._tmp.path().join("fake.log");
    std::env::set_var("FAKE_CLAUDE_LOG", &log);
    let backend = crate::claude_backend::DeskClaudeBackend::new(e.desk.paths.data_dir.clone(), e.desk.host(), Default::default());
    e.desk.set_claude(backend);
    let d = &e.desk;
    let a = engine::create_task(d, "mega", new_task("Живая")).await.unwrap();
    engine::move_task(d, "mega", &a.id, "move_to_planning", true).await.unwrap();
    // fake-claude отвечает «echo: …» — ход кончается, фаза готова.
    let mut ready = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if task(&e, &a.id).phase_status.as_deref() == Some("ready") {
            ready = true;
            break;
        }
    }
    let t = task(&e, &a.id);
    assert!(ready, "фаза не закончилась: {t:?}");
    // fake-claude отвечает последним абзацем сообщения: у Planning это просьба о критериях готовности (`quality/`).
    assert!(t.last_report.as_deref().unwrap_or("").contains("echo: The task has no acceptance criteria"), "{:?}", t.last_report);
    assert!(t.sdk_session_id.is_some());
    let text = std::fs::read_to_string(&log).unwrap();
    let first: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    let argv: Vec<String> = first["argv"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    assert!(argv.contains(&"--model=opus".to_string()), "{argv:?}");
    assert!(argv.contains(&"--effort=high".to_string()), "{argv:?}");
    assert!(argv.iter().any(|a| a.starts_with("--mcp-config=") && a.contains("board-mcp")), "{argv:?}");
    assert!(argv.iter().any(|a| a.starts_with("--allowedTools=") && a.contains("mcp__slvs")), "{argv:?}");
    assert!(!argv.iter().any(|a| a.contains("dangerously")), "{argv:?}");
    assert_eq!(first["cwd"].as_str().unwrap(), t.worktree.as_deref().unwrap());
    // Running — в тот же процесс CLI.
    engine::move_task(d, "mega", &a.id, "move_to_running", true).await.unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if task(&e, &a.id).last_report.as_deref().unwrap_or("").contains("Phase Running") {
            break;
        }
    }
    assert!(task(&e, &a.id).last_report.unwrap().contains("echo: Phase Running"));
    let spawns = std::fs::read_to_string(&log).unwrap().lines().filter(|l| l.contains("\"argv\"")).count();
    assert_eq!(spawns, 1, "одна сессия на все фазы");
    // У сообщения фазы в начале — блок плана агента; модель отвечает на последнюю строку.
    assert!(std::fs::read_to_string(&log).unwrap().contains("[ТВОЙ ПЛАН — приоритет]"));

    // Куратор: пределы вывода и сжатия в окружении, `/compact` между ходами при контексте > 50 %,
    // после сжатия — передача дел с планом и последним сообщением владельца.
    let before = std::fs::read_to_string(&log).unwrap().lines().count();
    let cur = session::ensure_curator(d, "mega", None).await.unwrap();
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    mcp::call(d, &curator, "plan_set", &json!({ "steps": ["Довести PR #350 до слияния", "Разобрать жалобу на ветки релиза"] })).await.unwrap();
    let send = |text: &str| {
        let (d, id, text) = (d.clone(), cur.id.clone(), text.to_string());
        async move {
            let st = d.claude().session(&id).unwrap();
            let m = OutgoingMessage { display_text: text.clone(), with_context: false, prompt: text, images: vec![], attachments: vec![] };
            let (to, m) = session::owner_message(&d, &st, m).await;
            d.claude().send(&to, m).await.unwrap();
        }
    };
    send("ctx 150000").await;
    let mut compacted = false;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if d.claude().session(&cur.id).is_some_and(|s| s.compactions == 1 && s.status == SessionStatus::Idle) {
            compacted = true;
            break;
        }
    }
    assert!(compacted, "сжатия нет: {:?}\n{}", d.claude().session(&cur.id), std::fs::read_to_string(&log).unwrap().lines().skip(before).map(|l| l.chars().take(300).collect::<String>()).collect::<Vec<_>>().join("\n"));
    send("привет").await;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if std::fs::read_to_string(&log).unwrap().contains("контекст сжат") {
            break;
        }
    }
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().skip(before).collect();
    let spawn: Value = serde_json::from_str(lines.iter().find(|l| l.contains("\"argv\"")).unwrap()).unwrap();
    let argv = spawn["argv"].to_string();
    assert!(argv.contains(r#"--settings={\"bashOutputMaxChars\":12000}"#), "{argv}");
    // Заданное в окружении панели (владельцем) не перебивается.
    let own = |k: &str, def: &str| std::env::var(k).unwrap_or_else(|_| def.to_string());
    assert_eq!(spawn["env"]["BASH_MAX_OUTPUT_LENGTH"], own("BASH_MAX_OUTPUT_LENGTH", "12000"));
    assert_eq!(spawn["env"]["CLAUDE_AUTOCOMPACT_PCT_OVERRIDE"], own("CLAUDE_AUTOCOMPACT_PCT_OVERRIDE", "70"));
    let user: Vec<&str> = lines.iter().copied().filter(|l| l.contains("\"type\":\"user\"")).collect();
    assert!(user.iter().any(|l| l.contains("/compact Keep verbatim")), "{user:?}");
    let last = user.last().unwrap();
    assert!(last.contains("[S.L.V.S. — передача дел]") && last.contains("контекст сжат") && last.contains("Довести PR #350") && last.contains("привет"), "{last}");
    // Замер: сколько уходит в ход (символы сообщения) — план и передача дел против окна модели.
    for l in &user {
        let v: Value = serde_json::from_str(l).unwrap();
        let t = v["message"]["content"].to_string();
        eprintln!("ход куратора: {} символов{}", t.chars().count(), if t.contains("передача дел") { " (с передачей дел)" } else { "" });
    }
    assert!(last.chars().count() < 8000, "передача дел компактна: {}", last.chars().count());
    e.desk.claude().close_all().await;
}

// ---------- важность, заморозка, колонки ----------

fn t_at(id: &str, status: &str, created: &str) -> Task {
    Task { id: id.into(), status: status.into(), created_at: created.into(), updated_at: created.into(), ..Task::default() }
}

#[test]
fn priority_order_and_dormant_sorting() {
    use super::store::Priority as P;
    let mut b = BoardFile::default();
    for (id, c) in [("old", "2026-01-01"), ("mid", "2026-01-02"), ("new", "2026-01-03"), ("low", "2026-01-04"), ("urg", "2026-01-05")] {
        let mut t = t_at(id, "planning", c);
        t.pending_phase = Some("planning".into());
        t.phase_status = Some("queued".into());
        b.tasks.push(t);
    }
    // Одинаковая важность и порядок — по возрасту.
    assert_eq!(engine::next_queued(&b).unwrap().id, "old");
    b.set_priority("low", P::Low, None).unwrap();
    b.set_priority("urg", P::Urgent, None).unwrap();
    assert_eq!(engine::next_queued(&b).unwrap().id, "urg", "срочная первой");
    // Заморозка: очередь её не берёт.
    b.task_mut("urg").unwrap().frozen = true;
    assert_eq!(engine::next_queued(&b).unwrap().id, "old");
    // Ручной порядок внутри уровня: new перед old.
    b.set_priority("new", P::Normal, Some("old")).unwrap();
    assert_eq!(engine::next_queued(&b).unwrap().id, "new");
    let normal: Vec<&str> = {
        let mut v: Vec<&Task> = b.tasks.iter().filter(|t| t.priority == P::Normal).collect();
        v.sort_by_key(|t| BoardFile::queue_key(t));
        v.iter().map(|t| t.id.as_str()).collect()
    };
    assert_eq!(normal, ["new", "old", "mid"]);
    assert!(b.set_priority("new", P::High, Some("new")).is_err());
    assert!(b.set_priority("nope", P::High, None).is_err());
    // Карточки: живые выше стоящих (заморожена, из agtx, ждёт зависимостей, агент остановлен).
    b.task_mut("mid").unwrap().phase_status = Some("exited".into());
    b.tasks.push(Task { agtx: Some(store::AgtxOrigin::default()), ..t_at("agtx", "planning", "2025-01-01") });
    b.tasks.push(Task { deps: vec!["low".into()], ..t_at("dep", "planning", "2025-01-01") });
    let order: Vec<&str> = b.sorted().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(order, ["new", "old", "low", "urg", "agtx", "dep", "mid"]);
    assert_eq!(b.dormant(b.task("urg").unwrap()).as_deref(), Some("заморожена"));
    assert_eq!(b.dormant(b.task("dep").unwrap()).as_deref(), Some("ждёт зависимостей"));
    assert!(b.dormant(b.task("agtx").unwrap()).unwrap().contains("agtx"));
    assert!(b.dormant(b.task("new").unwrap()).is_none());
    b.task_mut("urg").unwrap().curator = true;
    assert_eq!(b.dormant(b.task("urg").unwrap()).as_deref(), Some("делает куратор"));
    // Разбор и неизвестное значение в файле.
    assert_eq!(P::parse("срочно"), Some(P::Urgent));
    assert_eq!(P::parse("низкий"), Some(P::Low));
    assert_eq!(P::parse("zzz"), None);
    let t: Task = serde_json::from_value(json!({ "id": "x", "priority": "someday" })).unwrap();
    assert_eq!((t.priority, t.order, t.frozen), (P::Normal, 0, false));
    let t: Task = serde_json::from_value(json!({ "id": "x", "priority": "high" })).unwrap();
    assert_eq!(t.priority, P::High);
}

#[tokio::test]
async fn scheduler_starts_by_priority_and_never_frozen() {
    let e = env_with("merge", 1);
    let d = &e.desk;
    let mk = |title: &str, p: store::Priority| engine::NewTask { priority: p, ..new_task(title) };
    let a = engine::create_task(d, "mega", mk("A", store::Priority::Normal)).await.unwrap();
    let low = engine::create_task(d, "mega", mk("Низкая", store::Priority::Low)).await.unwrap();
    let urg = engine::create_task(d, "mega", mk("Срочная", store::Priority::Urgent)).await.unwrap();
    let fr = engine::create_task(d, "mega", mk("Замороженная", store::Priority::Urgent)).await.unwrap();
    engine::move_task(d, "mega", &a.id, "move_to_planning", true).await.unwrap();
    // Очередь в порядке создания: низкая, срочная, замороженная (тоже срочная, но позже заведена).
    for id in [&low.id, &urg.id, &fr.id] {
        assert_eq!(engine::move_task(d, "mega", id, "move_to_planning", true).await.unwrap()["queued"], true);
    }
    engine::freeze_task(d, "mega", &fr.id, true).await.unwrap();
    assert!(task(&e, &fr.id).frozen);
    assert!(format!("{:#}", engine::move_task(d, "mega", &fr.id, "move_to_running", true).await.unwrap_err()).contains("заморожена"));
    let session_of = |id: &str| {
        let created = e.fake.created.lock().unwrap();
        created.iter().position(|c| c.task_key.as_deref() == Some(format!("board:{id}").as_str())).map(|i| format!("s{i}"))
    };
    settle().await;
    e.fake.finish_turn("s0", "A готова");
    settle().await;
    assert_eq!(task(&e, &urg.id).phase_status.as_deref(), Some("working"), "срочная раньше низкой");
    assert_eq!(task(&e, &low.id).phase_status.as_deref(), Some("queued"));
    let s_urg = session_of(&urg.id).unwrap();
    e.fake.finish_turn(&s_urg, "срочная готова");
    settle().await;
    assert_eq!(task(&e, &low.id).phase_status.as_deref(), Some("working"), "замороженная срочная не стартует");
    assert!(session_of(&fr.id).is_none());
    // Разморозили: ждавшая фаза снова в очереди и стартует, когда освободится место.
    engine::freeze_task(d, "mega", &fr.id, false).await.unwrap();
    assert_eq!(task(&e, &fr.id).phase_status.as_deref(), Some("queued"));
    let s_low = session_of(&low.id).unwrap();
    e.fake.finish_turn(&s_low, "низкая готова");
    settle().await;
    assert_eq!(task(&e, &fr.id).phase_status.as_deref(), Some("working"));
    // Заморозка работающей: ход прерван, после разморозки — продолжение.
    engine::freeze_task(d, "mega", &fr.id, true).await.unwrap();
    let t = task(&e, &fr.id);
    assert_eq!((t.pending_phase.as_deref(), t.phase_status.as_deref()), (Some("resume"), Some("exited")));
}

#[tokio::test]
async fn mcp_priority_tools_and_column_settings_persist() {
    let e = env_with("merge", 0);
    let d = &e.desk;
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let id = |v: Value| v["id"].as_str().unwrap().to_string();
    let a = id(call(d, &curator, "create_task", json!({ "title": "А" })).await.unwrap());
    let b = id(call(d, &curator, "create_task", json!({ "title": "Б", "priority": "high" })).await.unwrap());
    let c = id(call(d, &curator, "create_task", json!({ "title": "В", "priority": "high" })).await.unwrap());
    assert!(call(d, &curator, "create_task", json!({ "title": "Г", "priority": "когда-нибудь" })).await.is_err());
    let ids = |v: &Value| v["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let list = call(d, &curator, "list_tasks", json!({ "verbose": true })).await.unwrap();
    assert_eq!(ids(&list), [b.clone(), c.clone(), a.clone()]);
    assert_eq!(list["tasks"][0]["priority"], "high");
    assert_eq!(list["tasks"][2]["priority"], "normal");
    // В поставить перед Б; А — срочная.
    call(d, &curator, "set_priority", json!({ "task_id": c, "level": "high", "before": b })).await.unwrap();
    call(d, &curator, "set_priority", json!({ "task_id": a, "level": "urgent" })).await.unwrap();
    assert!(call(d, &curator, "set_priority", json!({ "task_id": a, "level": "мега" })).await.is_err());
    let list = call(d, &curator, "list_tasks", json!({ "verbose": true })).await.unwrap();
    assert_eq!(ids(&list), [a.clone(), c.clone(), b.clone()]);
    // Замороженная — внизу и с причиной.
    call(d, &curator, "freeze_task", json!({ "task_id": a })).await.unwrap();
    let list = call(d, &curator, "list_tasks", json!({ "verbose": true })).await.unwrap();
    assert_eq!(ids(&list), [c.clone(), b.clone(), a.clone()]);
    assert_eq!(list["tasks"][2]["frozen"], true);
    assert_eq!(list["tasks"][2]["dormant"], "заморожена");
    assert!(task(&e, &a).history.iter().any(|h| h.kind == "priority"));
    // Колонки: по умолчанию пустые Planning/Review прячутся, скрытые сохраняются в файле доски.
    let board = engine::board_json(d, "mega").await.unwrap();
    assert_eq!(board["settings"]["autoHideEmpty"], true);
    assert_eq!(board["settings"]["mergePhases"], false);
    assert_eq!(board["tasks"][2]["id"], a.as_str(), "доска отдаёт карточки в порядке колонки");
    assert!(engine::set_settings(d, "mega", &json!({ "hiddenColumns": ["nope"] })).is_err());
    engine::set_settings(d, "mega", &json!({ "hiddenColumns": ["done", "review", "done"], "mergePhases": true })).unwrap();
    assert!(d.board.flush(std::time::Duration::from_secs(10)));
    let saved = store::load(&d.paths.data_dir, "mega").settings;
    assert_eq!(saved.hidden_columns, ["done", "review"]);
    assert!(saved.merge_phases && saved.auto_hide_empty);
    engine::set_settings(d, "mega", &json!({ "autoHideEmpty": false })).unwrap();
    assert!(d.board.flush(std::time::Duration::from_secs(10)));
    let saved = store::load(&d.paths.data_dir, "mega").settings;
    assert!(!saved.auto_hide_empty && saved.merge_phases, "частичное обновление не сбрасывает остальное");
    // Старый файл без настроек — значения по умолчанию.
    let old: BoardFile = serde_json::from_value(json!({ "tasks": [] })).unwrap();
    assert_eq!(old.settings, store::BoardSettings::default());
}

// ---------- важность через HTTP (как фронт: чип, ↑/↓, перетаскивание) ----------

/// Сервер как настоящий: маршруты, сторож доступа, локальный вход.
async fn serve(d: &Arc<Desk>) -> String {
    let app = crate::app::router(d.clone())
        .layer(axum::middleware::from_fn_with_state(d.clone(), crate::app::guard))
        .layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://localhost:{}", addr.port())
}

/// Чат задачи со страницы «Задачи» (ключ `agtx:<id>`) — та же сессия агента задачи, а не второй
/// собеседник в основном дереве. Все входы (карточка, страница, ссылка #N) дают один id сессии.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_page_chat_of_board_task_is_its_only_session() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let base = serve(&d).await;
    let http = reqwest::Client::new();
    let open = |key: String| {
        let (http, base) = (http.clone(), base.clone());
        async move { http.post(format!("{base}/api/claude/sessions")).json(&json!({ "projectId": "mega", "taskKey": key })).send().await.unwrap() }
    };
    let list = |key: String| {
        let (http, base) = (http.clone(), base.clone());
        async move {
            let r = http.get(format!("{base}/api/claude/sessions?project=mega&task={key}")).send().await.unwrap();
            assert!(r.status().is_success());
            r.json::<Value>().await.unwrap()
        }
    };
    let card = |id: String| {
        let (http, base) = (http.clone(), base.clone());
        async move { http.post(format!("{base}/api/p/mega/board/tasks/{id}/session")).json(&json!({})).send().await.unwrap().json::<Value>().await.unwrap() }
    };
    *e.fake.list_active.lock().unwrap() = true;
    let t = engine::create_task(&d, "mega", new_task("чат")).await.unwrap();
    // Backlog без разговора: чат открывается черновиком — без фазы, worktree и сессии.
    let v = card(t.id.clone()).await;
    assert_eq!(v["draft"], true, "{v}");
    assert_eq!(v["number"], t.number);
    assert!(list(format!("agtx:{}", t.id)).await["active"].as_array().unwrap().is_empty());
    assert_eq!(task(&e, &t.id).status, "backlog");
    assert!(task(&e, &t.id).worktree.is_none(), "открытие чата не заводит worktree");
    assert!(e.fake.created.lock().unwrap().is_empty());
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let own = task(&e, &t.id).session_id.unwrap();
    let created = e.fake.created.lock().unwrap().len();
    for key in [format!("agtx:{}", t.id), session::task_key(&t.id)] {
        let r = open(key.clone()).await;
        assert!(r.status().is_success());
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["id"], own.as_str());
        // Панель страницы задачи видит живую сессию агента (а не пустой «Чат задачи»).
        let l = list(key).await;
        assert_eq!(l["active"][0]["id"], own.as_str(), "{l}");
        assert_eq!(l["active"].as_array().unwrap().len(), 1);
    }
    for k in [t.id.clone(), t.number.to_string(), format!("%23{}", t.number)] {
        assert_eq!(card(k).await["id"], own.as_str());
    }
    assert_eq!(e.fake.created.lock().unwrap().len(), created, "новых сессий нет");
}

/// Первое сообщение в чате задачи из Backlog поднимает её агента, а задача остаётся в Backlog.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_message_in_backlog_chat_starts_agent_without_phase() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let base = serve(&d).await;
    let t = engine::create_task(&d, "mega", new_task("бэклог")).await.unwrap();
    let r = reqwest::Client::new()
        .post(format!("{base}/api/claude/sessions"))
        .json(&json!({ "projectId": "mega", "taskKey": format!("agtx:{}", t.id) }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.text().await.unwrap());
    let v: Value = r.json().await.unwrap();
    let now = task(&e, &t.id);
    assert_eq!(v["id"], now.session_id.as_deref().unwrap());
    assert_eq!(now.status, "backlog", "фаза не меняется");
    assert!(now.phase_status.is_none());
}

/// Задача Redmine на доске: чат вкладки «Задачи» (ключ — номер Redmine) — сессия её агента,
/// прежний чат по номеру — первая часть разговора агента.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redmine_tab_chat_is_board_agent_chat() {
    let e = env_full("merge", 3, json!({}), json!({ "redmine": true }));
    let d = e.desk.clone();
    *e.fake.list_active.lock().unwrap() = true;
    e.fake.stored.lock().unwrap().push(StoredSession {
        sdk_session_id: "11111111-1111-1111-1111-111111111111".into(),
        project_id: "mega".into(),
        task_key: Some("19206".into()),
        cwd: None,
        coordinator: None,
        title: "#19206".into(),
        created_at: "2026-11-01T00:00:00Z".into(),
        last_active_at: "2026-11-01T00:00:00Z".into(),
    });
    assert_eq!(session::board_task_of_key(&d, "mega", Some("19206")), None, "на доске её ещё нет");
    let t = engine::create_task(&d, "mega", engine::NewTask { redmine: Some(19206), ..new_task("redmine") }).await.unwrap();
    assert_eq!(session::board_task_of_key(&d, "mega", Some("19206")).as_deref(), Some(t.id.as_str()));
    assert_eq!(session::board_task_of_key(&d, "mega", Some("19207")), None);
    let parts = d.board.memory.get("mega", &super::memory::Agent::Task(t.id.clone())).parts;
    assert_eq!(parts, vec!["11111111-1111-1111-1111-111111111111".to_string()]);
    session::adopt_redmine_chats(&d, "mega", &t.id);
    assert_eq!(d.board.memory.get("mega", &super::memory::Agent::Task(t.id.clone())).parts.len(), 1, "повтор ничего не меняет");
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let own = task(&e, &t.id).session_id.unwrap();
    let base = serve(&d).await;
    let v: Value = reqwest::Client::new().get(format!("{base}/api/claude/sessions?project=mega&task=19206")).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["active"][0]["id"], own.as_str(), "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn priority_route_on_big_board_with_agtx_and_odd_ids() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    // Доска как у владельца: 68 задач — из agtx (только чтение), замороженные, ждущие фазы,
    // id вида `<repo>:<id>` и со спецзнаками.
    let mut ids = Vec::new();
    d.board
        .update("mega", |b| {
            for i in 0..68 {
                let id = match i {
                    0 => "acme-api:42".to_string(),
                    1 => "a b#c?d%e".to_string(),
                    2 => "агтх/7".to_string(),
                    _ => format!("t{i:02}"),
                };
                let status = ["backlog", "planning", "running", "review", "done"][i % 5];
                b.tasks.push(Task {
                    id: id.clone(),
                    title: format!("задача {i}"),
                    status: status.into(),
                    created_at: format!("2026-11-01T00:00:{i:02}Z"),
                    updated_at: format!("2026-11-01T00:00:{i:02}Z"),
                    agtx: (i % 7 == 3).then(|| store::AgtxOrigin { project_id: "mega".into(), task_id: format!("x{i}") }),
                    frozen: i % 11 == 4,
                    pending_phase: (i % 9 == 5 && status != "done").then(|| "running".to_string()),
                    phase_status: (i % 9 == 5 && status != "done").then(|| "queued".to_string()),
                    ..Task::default()
                });
                ids.push(id);
            }
        })
        .unwrap();
    let base = serve(&d).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let enc = |s: &str| {
        s.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect::<String>()
    };
    let post = |id: &str, body: Value| {
        let url = format!("{base}/api/p/mega/board/tasks/{}/priority", enc(id));
        let http = http.clone();
        async move { http.post(url).header("origin", "http://localhost:5173").json(&body).send().await }
    };
    // Чип: уровень каждой задачи (в конец уровня); ↑/↓ и перетаскивание: перед соседом.
    for (n, id) in ids.iter().enumerate() {
        let level = ["urgent", "high", "normal", "low"][n % 4];
        let r = post(id, json!({ "level": level, "before": null })).await.unwrap_or_else(|err| panic!("{id}: нет ответа: {err}"));
        assert_eq!(r.status(), 200, "{id}: {}", r.text().await.unwrap());
        let before = &ids[(n + 1) % ids.len()];
        let r = post(id, json!({ "level": "high", "before": before })).await.unwrap_or_else(|err| panic!("{id}: нет ответа: {err}"));
        let status = r.status();
        let text = r.text().await.unwrap();
        assert!(status == 200 || status == 400, "{id} перед {before}: {status} {text}");
        let board: Value = http.get(format!("{base}/api/p/mega/board")).send().await.unwrap().json().await.unwrap();
        assert_eq!(board["tasks"].as_array().unwrap().len(), 68);
    }
    // Ошибка — понятным текстом, а не обрывом.
    let r = post("нет-такой", json!({ "level": "high" })).await.unwrap();
    assert_eq!(r.status(), 400);
    assert!(r.text().await.unwrap().contains("нет на доске"));
    let r = post("t10", json!({ "level": "срочнее некуда" })).await.unwrap();
    assert_eq!(r.status(), 400);
}

/// Порядок карточек — полный (транзитивный) на смеси Done, стоящих и ручного порядка: прежний
/// компаратор нарушал транзитивность, и `sort_by` падал паникой (GET /board → «Load failed»).
#[test]
fn card_order_is_total_with_done_and_manual_order() {
    let mut b = BoardFile::default();
    for i in 0..24usize {
        let status = ["backlog", "running", "done", "review"][i % 4];
        b.tasks.push(Task {
            id: format!("t{i:02}"),
            status: status.into(),
            priority: store::Priority::ALL[i % 4],
            order: ((i * 37) % 50) as i64,
            frozen: i % 5 == 0,
            created_at: format!("2026-11-01T00:00:{:02}Z", (i * 13) % 60),
            updated_at: format!("2026-11-02T00:00:{:02}Z", (i * 7) % 60),
            ..Task::default()
        });
    }
    let t = &b.tasks;
    for x in t {
        for y in t {
            assert_eq!(b.cmp_cards(x, y), b.cmp_cards(y, x).reverse(), "{} {}", x.id, y.id);
            for z in t {
                if b.cmp_cards(x, y).is_le() && b.cmp_cards(y, z).is_le() {
                    assert!(b.cmp_cards(x, z).is_le(), "{} ≤ {} ≤ {}", x.id, y.id, z.id);
                }
            }
        }
    }
    let sorted = b.sorted();
    assert!(sorted.iter().skip_while(|t| t.status != "done").all(|t| t.status == "done"), "Done — в конце");
}

/// Долгий запуск сессии агента (worktree, прогрев `.godot`, CLI) не вешает доску: переходы
/// других задач, важность, заморозка и чтение доски идут сразу. Раньше запуск шёл под замком
/// проекта, и всё остальное ждало его до конца.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_session_start_does_not_block_board() {
    let e = env_with("ask", 3);
    let d = e.desk.clone();
    let a = engine::create_task(&d, "mega", new_task("долгий старт")).await.unwrap();
    let b = engine::create_task(&d, "mega", new_task("сосед")).await.unwrap();
    let c = engine::create_task(&d, "mega", new_task("заморозить")).await.unwrap();
    // B уже в Review: его перевод в Done не запускает сессий.
    d.board.update_task("mega", &b.id, |t| t.status = "review".into()).unwrap();
    *e.fake.delay.lock().unwrap() = Duration::from_secs(3);
    let (d2, a2) = (d.clone(), a.id.clone());
    let slow = tokio::spawn(async move { engine::move_task(&d2, "mega", &a2, "move_to_planning", true).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let quick = Duration::from_millis(1500);
    let started = std::time::Instant::now();
    tokio::time::timeout(quick, engine::move_task(&d, "mega", &b.id, "move_to_done", true)).await.expect("переход соседа ждал запуска сессии").unwrap();
    tokio::time::timeout(quick, engine::freeze_task(&d, "mega", &c.id, true)).await.expect("заморозка ждала").unwrap();
    engine::set_priority(&d, "mega", &c.id, "urgent", None).unwrap();
    tokio::time::timeout(quick, engine::board_json(&d, "mega")).await.expect("доска ждала").unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    // Пока сессия стартует, замок задачи A виден в диагностике.
    assert!(d.board.held_locks().iter().any(|l| l["key"].as_str().is_some_and(|k| k.ends_with(&format!("#task#{}", a.id)))), "{:?}", d.board.held_locks());
    let r = tokio::time::timeout(Duration::from_secs(10), slow).await.unwrap().unwrap().unwrap();
    assert_eq!(r["status"], "planning");
    assert_eq!(task(&e, &a.id).phase_status.as_deref(), Some("working"));
    assert_eq!(task(&e, &b.id).status, "done");
    assert!(task(&e, &c.id).frozen);
    assert!(d.board.held_locks().is_empty());
}

/// Доска как у владельца (68 задач: кириллица разной длины, из agtx с пропусками, равные
/// важность, порядок и время, пустые даты, замороженные, упавшие, Done): `GET /board`,
/// `list_tasks` и прогресс отвечают без паники.
#[tokio::test]
async fn realistic_board_renders_without_panic() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let titles = ["Высота этажа", "[ЗАМОРОЖЕНО] Облик слоя: свет и туман в нижних ярусах мегаструктуры, длинный заголовок с ё и эмодзи 🏗️", "Фикс", "", "Обрушение чанков при подгрузке"];
    d.board
        .update("mega", |b| {
            for i in 0..68usize {
                let status = ["backlog", "planning", "running", "review", "done"][i % 5];
                b.tasks.push(Task {
                    id: format!("{i:08x}"),
                    title: format!("{} {i}", titles[i % titles.len()]),
                    description: "описание ".repeat(i % 7),
                    status: status.into(),
                    priority: if i % 3 == 0 { store::Priority::Normal } else { store::Priority::ALL[i % 4] },
                    order: if i % 2 == 0 { 0 } else { 10 },
                    created_at: if i % 6 == 0 { String::new() } else { "2026-11-01T00:00:00Z".into() },
                    updated_at: if i % 4 == 0 { String::new() } else { "2026-11-02T00:00:00Z".into() },
                    agtx: (i % 7 == 2).then(|| store::AgtxOrigin { project_id: "mega".into(), task_id: String::new() }),
                    frozen: i % 10 == 1,
                    phase_status: [None, Some("failed"), Some("exited"), Some("queued"), Some("ready")][i % 5].map(String::from),
                    blocked_reason: (i % 5 == 1).then(|| "ошибка ".repeat(50)),
                    deps: if i % 9 == 3 { vec![format!("{:08x}", i + 1), "пропала".into()] } else { vec![] },
                    last_report: (i % 4 == 1).then(|| "итог ".repeat(300)),
                    ..Task::default()
                });
            }
        })
        .unwrap();
    let v = engine::board_json(&d, "mega").await.unwrap();
    assert_eq!(v["tasks"].as_array().unwrap().len(), 68);
    let _ = engine::progress(&d, "mega");
    let cur = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let r = call(&d, &cur, "list_tasks", json!({ "verbose": true })).await.unwrap();
    assert!(r.to_string().contains("Высота этажа"));
    assert_eq!(r["tasks"].as_array().unwrap().len(), 55, "verbose — тот же фильтр: без Done");
    // По умолчанию — шапка и строка на незавершённую задачу; Done только счётом.
    let text = call(&d, &cur, "list_tasks", json!({})).await.unwrap().as_str().unwrap().to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1 + 55, "{text}");
    assert!(lines[0].contains("done 13") && lines[1..].iter().all(|l| l.starts_with('#') && !l.contains(" done")), "{text}");
    // Длинные причины и отчёты обрезаны: строка короткая, ответ — тоже.
    assert!(lines.iter().all(|l| l.chars().count() < 700), "{text}");
    assert!(text.len() < 30_000, "{}", text.len());
    assert!(lines.iter().any(|l| l.contains("[ЗАМОРОЖЕНО]") && l.contains("стоит: заморожена")), "{text}");
    assert!(lines.iter().filter(|l| l.contains("[ЗАМОРОЖЕНО]")).all(|l| l.contains("длинный заг…")), "{text}");
    // В deps — только незакрытые: у задачи 3 зависимость 4 уже в Done.
    let deps = lines.iter().find(|l| l.contains(" 00000003 ")).unwrap();
    assert!(deps.ends_with("| deps: пропала (нет на доске)"), "{deps}");
    // Фильтры: колонка и предел.
    let done = call(&d, &cur, "list_tasks", json!({ "column": "done", "limit": 5 })).await.unwrap().as_str().unwrap().to_string();
    assert_eq!(done.lines().count(), 1 + 5, "{done}");
    assert!(done.lines().next().unwrap().contains("ещё 8 за limit") && done.lines().skip(1).all(|l| l.contains(" done ")), "{done}");
    let review = call(&d, &cur, "list_tasks", json!({ "column": "Review" })).await.unwrap().as_str().unwrap().to_string();
    assert!(review.lines().skip(1).all(|l| l.contains(" review")) && review.lines().count() == 1 + 13, "{review}");
    assert!(call(&d, &cur, "list_tasks", json!({ "column": "wip" })).await.is_err());
}

/// Длинный ответ инструмента — в файл: модели начало и путь, файлов не больше предела.
#[test]
fn long_tool_reply_spills_to_file() {
    let e = env_with("merge", 3);
    let short = "коротко".to_string();
    assert_eq!(super::mcp_out::spill(&e.desk, "mega", "x", short.clone()), short);
    let long: String = (0..3000).map(|i| format!("строка {i}\n")).collect();
    let mut last = String::new();
    for _ in 0..33 {
        last = super::mcp_out::spill(&e.desk, "mega", "get_state", long.clone());
    }
    assert!(last.len() < 5_000 && last.starts_with("строка 0\n") && last.contains("КБ"), "{last}");
    let path = last.rsplit("целиком: ").next().unwrap().trim_end_matches(" (Read/Grep)]");
    assert_eq!(std::fs::read_to_string(path).unwrap(), long);
    assert_eq!(std::fs::read_dir(Path::new(path).parent().unwrap()).unwrap().count(), 30);
}

// ---------- заморозка по заголовку, номера, один куратор, очистка истории ----------

#[test]
fn frozen_title_prefix_becomes_real_frozen_state() {
    let cases = [
        ("[ЗАМОРОЖЕНО] Высота этажа", Some("Высота этажа")),
        ("[заморожено]Облик слоя", Some("Облик слоя")),
        ("(FROZEN) Fix lights", Some("Fix lights")),
        ("{Frozen} — туман", Some("туман")),
        ("ЗАМОРОЖЕНО: лестницы", Some("лестницы")),
        ("Frozen: shaders", Some("shaders")),
        ("  [ Заморожена ]  Строители", Some("Строители")),
        ("Freeze UI on save", None),
        ("Замороженные задачи внизу", None),
        ("Frozenset в Python", None),
        ("[ЗАМОРОЖЕНО]", None),
    ];
    for (title, want) in cases {
        assert_eq!(store::strip_frozen_prefix(title).as_deref(), want, "{title}");
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut b = BoardFile::default();
    b.tasks.push(Task { id: "a".into(), title: "[ЗАМОРОЖЕНО] Высота этажа".into(), status: "backlog".into(), ..Task::default() });
    b.tasks.push(Task { id: "b".into(), title: "[FROZEN] старое".into(), status: "done".into(), ..Task::default() });
    b.tasks.push(Task { id: "c".into(), title: "Обычная".into(), status: "backlog".into(), ..Task::default() });
    store::save(tmp.path(), "p", &b).unwrap();
    let back = store::load(tmp.path(), "p");
    let a = back.task("a").unwrap();
    assert_eq!((a.title.as_str(), a.frozen), ("Высота этажа", true));
    assert_eq!(back.dormant(a).as_deref(), Some("заморожена"), "замороженная тонет вниз колонки");
    let done = back.task("b").unwrap();
    assert_eq!((done.title.as_str(), done.frozen), ("старое", false), "Done не замораживается");
    assert!(!back.task("c").unwrap().frozen);
    // Перенос сохранён в файл: при следующей загрузке переносить нечего.
    assert_eq!(store::load(tmp.path(), "p").clone().migrate_frozen_titles(), 0);
    // Импорт из agtx — так же.
    let t = crate::types::AgtxTask { id: "9".into(), title: "[ЗАМОРОЖЕНО] Облик слоя".into(), status: "backlog".into(), ..Default::default() };
    let imported = super::migrate::from_agtx(&t, "mega", None);
    assert_eq!((imported.title.as_str(), imported.frozen), ("Облик слоя", true));
}

#[tokio::test]
async fn task_numbers_backfill_stay_stable_and_resolve() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    // Старая доска без номеров: номера по времени заведения.
    d.board
        .update("mega", |b| {
            for (id, at) in [("zz", "2026-01-03T00:00:00Z"), ("aa", "2026-01-01T00:00:00Z"), ("mm", "2026-01-02T00:00:00Z")] {
                b.tasks.push(Task { id: id.into(), title: id.into(), status: "backlog".into(), created_at: at.into(), ..Task::default() });
            }
            assert_eq!(b.ensure_numbers(), 3);
        })
        .unwrap();
    let nums = |d: &Arc<Desk>| d.board.get("mega").tasks.iter().map(|t| (t.id.clone(), t.number)).collect::<Vec<_>>();
    assert_eq!(nums(&d), vec![("zz".into(), 3), ("aa".into(), 1), ("mm".into(), 2)]);
    let t4 = engine::create_task(&d, "mega", new_task("четвёртая")).await.unwrap();
    assert_eq!(t4.number, 4);
    engine::delete_task(&d, "mega", &t4.id).await.unwrap();
    let t5 = engine::create_task(&d, "mega", new_task("пятая")).await.unwrap();
    assert_eq!(t5.number, 5, "удалённый номер не переиспользуется");
    let b = d.board.get("mega");
    assert_eq!(b.resolve("#2").map(|t| t.id.as_str()), Some("mm"));
    assert_eq!(b.resolve("5").map(|t| t.id.as_str()), Some(t5.id.as_str()));
    assert_eq!(b.resolve("aa").map(|t| t.number), Some(1));
    assert!(b.resolve("#99").is_none() && b.resolve("#0").is_none());
    // MCP: номер вместо id в любом параметре-задаче.
    let cur = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let got = call(&d, &cur, "get_task", json!({ "task_id": "#2" })).await.unwrap();
    assert_eq!(got["id"], "mm");
    call(&d, &cur, "set_priority", json!({ "task_id": "3", "level": "high", "before": "#1" })).await.unwrap();
    assert_eq!(d.board.get("mega").task("zz").unwrap().priority, store::Priority::High);
    let r = call(&d, &cur, "create_task", json!({ "title": "зависит", "deps": ["#1", "mm"] })).await.unwrap();
    let dep = d.board.get("mega").task(r["id"].as_str().unwrap()).cloned().unwrap();
    assert_eq!(dep.deps, vec!["aa".to_string(), "mm".to_string()]);
    assert_eq!(dep.number, 6);
    let list = call(&d, &cur, "list_tasks", json!({ "verbose": true })).await.unwrap();
    assert!(list["tasks"].as_array().unwrap().iter().all(|t| t["number"].as_u64().unwrap() > 0));
    let v = engine::board_json(&d, "mega").await.unwrap();
    assert!(v["tasks"].as_array().unwrap().iter().any(|t| t["number"] == 2 && t["id"] == "mm"));
}

pub(crate) fn stored(id: &str, title: &str, coordinator: bool, at: &str, key: Option<&str>) -> StoredSession {
    StoredSession {
        sdk_session_id: id.into(),
        project_id: "mega".into(),
        task_key: key.map(String::from),
        cwd: None,
        coordinator: coordinator.then_some(true),
        title: title.into(),
        created_at: at.into(),
        last_active_at: at.into(),
    }
}

#[tokio::test]
async fn one_curator_per_project_and_duplicates_become_old_chats() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    // Дубли куратора из прежних версий: куратор — самый свежий, остальные — старые чаты.
    *e.fake.stored.lock().unwrap() = vec![
        stored("old-cur", "Куратор · Mega", true, "2026-11-01T00:00:00Z", None),
        stored("new-cur", "Куратор · Mega", true, "2026-11-05T00:00:00Z", None),
        stored("general", "Mega", false, "2026-11-06T00:00:00Z", None),
        stored("coord", "Координатор доски · Mega", true, "2026-11-07T00:00:00Z", None),
    ];
    assert_eq!(session::pick_curator(&e.fake.all_stored_sessions(), "mega", &[]).map(|s| s.sdk_session_id), Some("new-cur".into()));
    let s1 = session::ensure_curator(&d, "mega", None).await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap()[0].resume.as_deref(), Some("new-cur"));
    // Второй раз — та же сессия, новой не заводится.
    let s2 = session::ensure_curator(&d, "mega", None).await.unwrap();
    assert_eq!(s1.id, s2.id);
    assert_eq!(e.fake.created.lock().unwrap().len(), 1);
    let locked = |id: &str| crate::chats::protection(&d, &e.fake.find_stored_session(id).unwrap());
    // Защищён только нынешний куратор (его sdk у сессии — sdk-s0).
    e.fake.stored.lock().unwrap().push(stored("sdk-s0", "Куратор · Mega", true, "2026-11-08T00:00:00Z", None));
    assert!(locked("sdk-s0").is_some());
    assert!(locked("old-cur").is_none() && locked("general").is_none());

    // Чат проекта через общий маршрут сессий — тот же куратор; старый чат проекта не продолжается.
    let base = serve(&d).await;
    let http = reqwest::Client::new();
    let post = |body: Value| http.post(format!("{base}/api/claude/sessions")).header("origin", "http://localhost").json(&body).send();
    let r: Value = post(json!({ "projectId": "mega" })).await.unwrap().json().await.unwrap();
    assert_eq!(r["id"], s1.id);
    let r: Value = post(json!({ "projectId": "mega", "resume": "sdk-s0" })).await.unwrap().json().await.unwrap();
    assert_eq!(r["id"], s1.id);
    let r = post(json!({ "projectId": "mega", "resume": "general" })).await.unwrap();
    assert_eq!(r.status(), 409);
    assert_eq!(e.fake.created.lock().unwrap().len(), 1, "второго куратора нет");
    let list: Value = http.get(format!("{base}/api/claude/sessions?project=mega&task=none")).send().await.unwrap().json().await.unwrap();
    assert_eq!(list["board"]["curator"]["sessionId"], s1.id);
}

#[tokio::test]
async fn clear_history_switches_curator_and_task_slots() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let s0 = session::ensure_curator(&d, "mega", None).await.unwrap();
    e.fake.stored.lock().unwrap().push(stored("sdk-s0", "Куратор · Mega", true, "2026-11-01T00:00:00Z", None));
    // Куратор: прежний разговор — в старых чатах, место занимает новый без --resume.
    let (s1, old) = session::reset_curator(&d, "mega", None, true).await.unwrap();
    assert_eq!(old.as_deref(), Some("sdk-s0"));
    assert_ne!(s1.id, s0.id);
    assert_eq!(e.fake.session(&s0.id).unwrap().status, SessionStatus::Closed);
    assert_eq!(e.fake.created.lock().unwrap()[1].resume, None);
    let cur = d.board.get("mega").curator.clone();
    assert_eq!(cur.retired, vec!["sdk-s0".to_string()]);
    assert!(crate::chats::protection(&d, &e.fake.find_stored_session("sdk-s0").unwrap()).is_none(), "прежний — обычный старый чат");
    // После перезапуска (сессии нет, sdk нет) прежний не подхватывается снова.
    d.board.update("mega", |b| {
        b.curator.session_id = None;
        b.curator.sdk_session_id = None;
    }).unwrap();
    session::adopt_stored_curator(&d, "mega");
    assert_eq!(d.board.get("mega").curator.sdk_session_id, None);
    // «Сделать куратором» старый чат.
    e.fake.stored.lock().unwrap().push(stored("general", "Mega", false, "2026-11-02T00:00:00Z", None));
    let (s2, _) = session::adopt_curator(&d, "mega", "general").await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap().last().unwrap().resume.as_deref(), Some("general"));
    assert_eq!(d.board.get("mega").curator.session_id.as_deref(), Some(s2.id.as_str()));

    // Задача: во время хода — нельзя; после — новая сессия, фаза заново.
    let t = engine::create_task(&d, "mega", new_task("чат")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let first = task(&e, &t.id).session_id.unwrap();
    assert!(engine::reset_task_chat(&d, "mega", &t.id, true).await.is_err(), "агент работает");
    e.fake.finish_turn(&first, "план готов");
    settle().await;
    let (r, old) = engine::reset_task_chat(&d, "mega", &t.id, true).await.unwrap();
    assert_eq!(r["restarted"], true);
    assert_eq!(old.as_deref(), Some(format!("sdk-{first}").as_str()));
    settle().await;
    let after = task(&e, &t.id);
    let second = after.session_id.clone().unwrap();
    assert_ne!(second, first);
    assert_eq!(after.status, "planning");
    assert_eq!(after.phase_status.as_deref(), Some("working"));
    let created = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!(created.resume, None, "новый разговор задачи");
    assert!(e.fake.sent_to(&second).iter().any(|m| m.contains(&d.config().board.short_prompts.planning)), "фаза начата заново");
}

/// Длинный прежний разговор: первая просьба, `n` ходов по ~2 КБ, последний ход оборвался на команде.
fn long_convo(tag: &str, n: usize) -> Vec<ChatItem> {
    let user = |i: usize, text: String| ChatItem::User { id: format!("u{i}"), ts: "2026-12-02T10:00:00Z".into(), text, with_context: false, attachments: None, queued: None };
    let mut v = vec![user(0, format!("ПЕРВАЯ ПРОСЬБА {tag}"))];
    for i in 1..n {
        v.push(user(i, format!("просьба {i} МЕТКА-{i}-{tag} {}", "x".repeat(800))));
        v.push(ChatItem::Assistant { id: format!("a{i}"), ts: "2026-12-02T10:00:00Z".into(), text: format!("ответ {i} {}", "y".repeat(1200)), streaming: false, parent_id: None });
    }
    v.push(user(n, format!("ПОСЛЕДНЯЯ ПРОСЬБА {tag}")));
    v.push(ChatItem::Tool {
        id: "t-last".into(),
        ts: "2026-12-02T10:00:00Z".into(),
        name: "Bash".into(),
        input: json!({ "command": "cargo clippy" }),
        status: ToolStatus::Running,
        result: None,
        parent_id: None,
        end_ts: None,
        subagent: None,
    });
    v
}

/// Выжимка в передаче дел после «Очистить историю» (куратор и агент задачи) и `read_history`.
#[tokio::test]
async fn clear_history_hands_over_digest_and_read_history() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let budget = d.config().board.context.handoff_tokens;
    assert_eq!(budget, desk_claude::digest::DEFAULT_TOKENS);
    let _s0 = session::ensure_curator(&d, "mega", None).await.unwrap();
    e.fake.history.lock().unwrap().insert("sdk-s0".into(), long_convo("куратора", 80));
    session::reset_curator(&d, "mega", None, true).await.unwrap();
    let msg = OutgoingMessage { display_text: "НОВОЕ СООБЩЕНИЕ".into(), with_context: false, prompt: "НОВОЕ СООБЩЕНИЕ".into(), images: vec![], attachments: vec![] };
    let p = super::memory::prepare_for(&d, "mega", &super::memory::Agent::Curator, msg.clone()).prompt;
    let start = p.find(desk_claude::oversize::TURNS_HEADING).expect("раздел выжимки");
    let end = p.find("[/передача дел]").unwrap();
    let digest = &p[start..end];
    assert!(desk_claude::digest::tokens(digest) <= budget + 50, "бюджет: {}", desk_claude::digest::tokens(digest));
    let (first, omitted, last) = (digest.find("ПЕРВАЯ ПРОСЬБА куратора").unwrap(), digest.find("опущено ходов").unwrap(), digest.find("ПОСЛЕДНЯЯ ПРОСЬБА куратора").unwrap());
    assert!(first < omitted && omitted < last && digest.contains("оборвался") && digest.contains("read_history"));
    assert!(p.ends_with("НОВОЕ СООБЩЕНИЕ"), "сообщение владельца целиком после блока");
    // Выжимка — один раз: следующий ход без неё.
    assert!(!super::memory::prepare_for(&d, "mega", &super::memory::Agent::Curator, msg).prompt.contains(desk_claude::oversize::TURNS_HEADING));
    // read_history: опущенные ходы по номерам и поиском, ответ в пределе.
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let r = call(&d, &curator, "read_history", json!({ "from": 3, "to": 4 })).await.unwrap();
    assert_eq!(r["conversation"], "sdk-s0");
    assert_eq!(r["totalTurns"], 81, "первая просьба, 79 ходов, последний");
    assert_eq!(r["turns"].as_array().unwrap().iter().map(|t| t["n"].as_u64().unwrap()).collect::<Vec<_>>(), vec![3, 4]);
    assert!(r["turns"][0]["text"].as_str().unwrap().contains("МЕТКА-2-куратора"));
    let r = call(&d, &curator, "read_history", json!({ "query": "метка-17-КУРАТОРА" })).await.unwrap();
    assert_eq!(r["turns"].as_array().unwrap().len(), 1);
    assert_eq!(r["turns"][0]["n"], 18);
    let r = call(&d, &curator, "read_history", json!({ "max_chars": 3000 })).await.unwrap();
    assert!(r["truncated"].as_bool().unwrap() && r["nextFrom"].as_u64().is_some());
    assert!(r["turns"].as_array().unwrap().iter().map(|t| t["text"].as_str().unwrap().len()).sum::<usize>() <= 3000);
    assert!(call(&d, &curator, "read_history", json!({ "part": "чужой" })).await.is_err());

    // Агент задачи: «Очистить историю» — первый ход новой сессии с выжимкой прежнего разговора.
    let t = engine::create_task(&d, "mega", new_task("чат")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let first = task(&e, &t.id).session_id.unwrap();
    e.fake.finish_turn(&first, "план готов");
    settle().await;
    e.fake.history.lock().unwrap().insert(format!("sdk-{first}"), long_convo("агента", 40));
    engine::reset_task_chat(&d, "mega", &t.id, true).await.unwrap();
    settle().await;
    let second = task(&e, &t.id).session_id.unwrap();
    let sent = e.fake.sent_to(&second);
    let m = sent.first().expect("первый ход");
    assert!(m.contains("[S.L.V.S. — передача дел]") && m.contains(desk_claude::oversize::TURNS_HEADING) && m.contains("ПЕРВАЯ ПРОСЬБА агента") && m.contains("ПОСЛЕДНЯЯ ПРОСЬБА агента"), "{m}");
    assert!(m.contains(&d.config().board.short_prompts.planning), "фаза после выжимки");
    let agent = Caller { project: "mega".into(), role: Role::Task(t.id.clone()), chat: None };
    let r = call(&d, &agent, "read_history", json!({ "query": "МЕТКА-5-агента" })).await.unwrap();
    assert_eq!(r["turns"][0]["n"], 6);
    // «Удалить совсем» — без выжимки.
    let third_first = second.clone();
    e.fake.finish_turn(&third_first, "ок");
    settle().await;
    engine::reset_task_chat(&d, "mega", &t.id, false).await.unwrap();
    settle().await;
    let third = task(&e, &t.id).session_id.unwrap();
    assert!(e.fake.sent_to(&third).iter().all(|m| !m.contains("ПЕРВАЯ ПРОСЬБА агента")));
}

/// Разговор куратора слишком большой для провайдера: новый разговор, в передаче дел — выжимка прежнего.
#[tokio::test]
async fn oversize_curator_gets_digest() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let s0 = session::ensure_curator(&d, "mega", None).await.unwrap();
    e.fake.history.lock().unwrap().insert("sdk-s0".into(), long_convo("до переполнения", 60));
    d.board.update("mega", |b| b.curator.session_id = None).unwrap();
    e.fake.close_session(&s0.id).await;
    *e.fake.oversize.lock().unwrap() = true;
    session::ensure_curator(&d, "mega", None).await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap().last().unwrap().resume.as_deref(), Some("sdk-s0"));
    let msg = OutgoingMessage { display_text: "дальше".into(), with_context: false, prompt: "дальше".into(), images: vec![], attachments: vec![] };
    let p = super::memory::prepare_for(&d, "mega", &super::memory::Agent::Curator, msg).prompt;
    assert!(p.contains("слишком большой") && p.contains(desk_claude::oversize::TURNS_HEADING), "{p}");
    assert!(p.find("ПЕРВАЯ ПРОСЬБА до переполнения").unwrap() < p.find("ПОСЛЕДНЯЯ ПРОСЬБА до переполнения").unwrap());
}

// ---------- провайдер модели и разговор агента ----------

fn logs(e: &Env, id: &str, kind: &str) -> Vec<String> {
    task(e, id).history.iter().filter(|h| h.kind == kind).map(|h| h.text.clone()).collect()
}

/// Агент задачи в Running, первый ход закончен (разговор CLI известен).
async fn running_task(e: &Env, title: &str) -> (Task, String) {
    let t = engine::create_task(&e.desk, "mega", new_task(title)).await.unwrap();
    engine::move_task(&e.desk, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let s = task(e, &t.id).session_id.unwrap();
    e.fake.finish_turn(&s, "работаю");
    settle().await;
    (t, s)
}

/// Failover на модель другого провайдера (Claude → Cursor) и возврат на свою — каждый раз новый
/// разговор с передачей дел, прежний — «Предыдущая часть»; смена модели у того же провайдера —
/// `--resume` прежнего разговора.
#[tokio::test]
async fn provider_switch_starts_new_conversation_same_provider_resumes() {
    use crate::failover::Role as FRole;
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let own = d.config().board.default_model.clone();
    let (t, s0) = running_task(&e, "провайдер").await;
    assert_eq!(task(&e, &t.id).sdk_model.as_deref(), Some(own.as_str()));
    let env = crate::failover_desk::DeskFailoverEnv::shared(&d);
    let agent = super::memory::Agent::Task(t.id.clone());

    // Claude → Cursor: без --resume, прежний разговор — часть истории агента.
    let s1 = env.restart(&e.fake.session(&s0).unwrap(), FRole::Task, Some("cursor/claude-haiku-5-5-high".into()), false).await.unwrap();
    let c1 = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!((c1.model.as_deref(), c1.resume.as_deref()), (Some("cursor/claude-haiku-5-5-high"), None), "другой провайдер — новый разговор");
    assert_eq!(e.fake.session(&s0).unwrap().status, SessionStatus::Closed);
    let mem = d.board.memory.get("mega", &agent);
    assert!(mem.parts.contains(&format!("sdk-{s0}")), "прежний разговор — «Предыдущая часть»: {:?}", mem.parts);
    if d.config().board.memory.enabled {
        assert!(mem.handoff.iter().any(|h| h.contains("другого провайдера")), "передача дел: {:?}", mem.handoff);
    }
    assert!(logs(&e, &t.id, "session").iter().any(|l| l.contains("другой провайдер") && l.contains("cursor/claude-haiku-5-5-high")));
    settle().await;
    let t1 = task(&e, &t.id);
    assert_eq!((t1.sdk_session_id.clone(), t1.sdk_model.as_deref()), (Some(format!("sdk-{s1}")), Some("cursor/claude-haiku-5-5-high")));

    // Cursor → Cursor (другая модель того же провайдера): тот же разговор.
    let s2 = env.restart(&e.fake.session(&s1).unwrap(), FRole::Task, Some("cursor/grok-4.7-high".into()), false).await.unwrap();
    let c2 = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!((c2.model.as_deref(), c2.resume.clone()), (Some("cursor/grok-4.7-high"), Some(format!("sdk-{s1}"))), "тот же провайдер — --resume");
    settle().await;

    // Возврат на свою модель (как `return_one`): снова новый разговор, а не --resume запасного.
    let prev = task(&e, &t.id).sdk_session_id.unwrap();
    let s3 = env.restart(&e.fake.session(&s2).unwrap(), FRole::Task, Some(own.clone()), false).await.unwrap();
    env.task_switched("mega", &t.id, None, None).await;
    let c3 = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!((c3.model.as_deref(), c3.resume.as_deref()), (Some(own.as_str()), None), "возврат на свою — новый разговор");
    assert!(d.board.memory.get("mega", &agent).parts.contains(&prev));
    assert!(logs(&e, &t.id, "session").iter().any(|l| l == &format!("сессия {s3} на {own}")));
    assert_eq!(task(&e, &t.id).failover_model, None);
}

/// Куратор возвращает задачу с явной моделью (`move_task resume`, `model`), а живая сессия агента —
/// на запасной: она закрывается, агент поднимается на выбранной модели в новом разговоре
/// (другой провайдер), в журнале — «сессия … на <модель>».
#[tokio::test]
async fn explicit_model_on_resume_restarts_live_session_on_it() {
    use crate::failover::Role as FRole;
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let (t, s0) = running_task(&e, "явная модель").await;
    let env = crate::failover_desk::DeskFailoverEnv::shared(&d);
    let s1 = env.restart(&e.fake.session(&s0).unwrap(), FRole::Task, Some("cursor/claude-haiku-5-5-high".into()), false).await.unwrap();
    env.task_switched("mega", &t.id, Some("cursor/claude-haiku-5-5-high"), Some("Claude недоступен")).await;
    d.board.update_task("mega", &t.id, |t| t.retry_model = Some("cursor/claude-haiku-5-5-low".into())).unwrap();
    settle().await;
    let n =e.fake.created.lock().unwrap().len();
    super::actions::move_task(&d, "mega", &t.id, "resume", Some("claude-opus-5-5"), false, super::actions::Who::Curator).await.unwrap();
    settle().await;
    assert_eq!(e.fake.session(&s1).unwrap().status, SessionStatus::Closed, "сессия на запасной закрыта");
    let created = e.fake.created.lock().unwrap().clone();
    assert_eq!(created.len(), n + 1, "новая сессия");
    let c = created.last().unwrap();
    assert_eq!((c.model.as_deref(), c.resume.as_deref()), (Some("claude-opus-5-5"), None), "выбранная модель, новый разговор (другой провайдер)");
    let after = task(&e, &t.id);
    assert_ne!(after.session_id.as_deref(), Some(s1.as_str()));
    assert_eq!((after.failover_model.as_deref(), after.retry_model.as_deref(), after.launched_model.as_deref()), (None, None, Some("claude-opus-5-5")));
    let session_log = logs(&e, &t.id, "session");
    assert!(session_log.iter().any(|l| l.contains("выбрана модель claude-opus-5-5") && l.contains(&s1)), "{session_log:?}");
    assert!(session_log.iter().any(|l| l == &format!("сессия {} на claude-opus-5-5", after.session_id.clone().unwrap())), "{session_log:?}");
    // Та же модель ещё раз — живая сессия остаётся.
    let live = after.session_id.clone().unwrap();
    e.fake.finish_turn(&live, "работаю");
    settle().await;
    super::actions::move_task(&d, "mega", &t.id, "resume", Some("claude-opus-5-5"), false, super::actions::Who::Curator).await.unwrap();
    settle().await;
    assert_eq!(task(&e, &t.id).session_id.as_deref(), Some(live.as_str()), "модель та же — перезапуска нет");
}

/// `retry_model` на запасном провайдере не уводит агента, когда своя модель доступна: запуск на
/// своей, `retry_model` снят. Модель того же провайдера (или из `retryModels`) — берётся.
#[tokio::test]
async fn foreign_retry_model_ignored_while_own_model_available() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let own = d.config().board.default_model.clone();
    let (t, s0) = running_task(&e, "ретрай").await;
    d.board.update_task("mega", &t.id, |t| t.retry_model = Some("cursor/claude-haiku-5-5-low".into())).unwrap();
    d.claude().close_session(&s0).await;
    let ctx = engine::ctx(&d, "mega").unwrap();
    engine::ensure_task_session(&d, &ctx, &t.id).await.unwrap();
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!((c.model.as_deref(), c.resume.clone()), (Some(own.as_str()), Some(format!("sdk-{s0}"))), "своя модель, тот же разговор");
    let after = task(&e, &t.id);
    assert_eq!(after.retry_model, None);
    assert!(logs(&e, &t.id, "retry").iter().any(|l| l.contains("отменён") && l.contains("cursor/claude-haiku-5-5-low")));
    // Тот же провайдер — перезапуск на ней.
    let s1 = after.session_id.unwrap();
    d.board.update_task("mega", &t.id, |t| t.retry_model = Some("sonnet".into())).unwrap();
    d.claude().close_session(&s1).await;
    engine::ensure_task_session(&d, &ctx, &t.id).await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap().last().unwrap().model.as_deref(), Some("sonnet"));
    // Возврат с запасной на свою снимает `retry_model` другого провайдера.
    d.board.update_task("mega", &t.id, |t| t.retry_model = Some("cursor/claude-haiku-5-5-low".into())).unwrap();
    crate::failover_desk::DeskFailoverEnv::shared(&d).task_switched("mega", &t.id, None, None).await;
    assert_eq!(task(&e, &t.id).retry_model, None);
}

// ---------- страница задач из локального хранилища ----------

/// Страница задач и доска показывают одну и ту же задачу одинаково: колонка, фаза, номер и
/// процент — из одной доски и одной функции прогресса.
#[tokio::test]
async fn tasks_page_matches_board_status_and_progress() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let a = engine::create_task(&d, "mega", new_task("бегущая")).await.unwrap();
    let b = engine::create_task(&d, "mega", new_task("[ЗАМОРОЖЕНО] стоит")).await.unwrap();
    engine::move_task(&d, "mega", &a.id, "move_to_running", true).await.unwrap();
    settle().await;
    let project = d.config().projects[0].clone();
    let page = crate::work_sync::page(&d, &project, false).await.unwrap();
    let board = engine::board_json(&d, "mega").await.unwrap();
    let progress = engine::progress(&d, "mega");
    for id in [&a.id, &b.id] {
        let bt = board["tasks"].as_array().unwrap().iter().find(|t| t["id"] == id.as_str()).unwrap();
        let wt = crate::work_sync::board_task(&page, id).expect("задача доски на странице задач");
        assert!(wt.agtx.is_none(), "своя доска — без формы agtx");
        let mark = wt.board.as_ref().unwrap();
        assert_eq!(mark.status, bt["status"].as_str().unwrap());
        assert_eq!(mark.phase.as_deref(), bt["phaseStatus"].as_str());
        assert_eq!(mark.number, bt["number"].as_u64().unwrap());
        assert_eq!(mark.frozen, bt["frozen"].as_bool().unwrap());
        assert_eq!(mark.percent, progress[id.as_str()].percent, "тот же процент, что на доске");
        assert_eq!(wt.readiness.percent, u32::from(progress[id.as_str()].percent));
    }
    // Задача ушла в Done на доске — страница (даже из кэша) показывает это сразу.
    engine::move_task(&d, "mega", &a.id, "move_to_done", true).await.unwrap();
    let page = crate::work_sync::page(&d, &project, false).await.unwrap();
    assert_eq!(crate::work_sync::board_task(&page, &a.id).unwrap().stage, crate::types::Stage::Done);
}

/// Запрос страницы не ходит в сеть: `gh`, который висит, не задерживает ответ; синхронизация
/// подтягивает GitHub в локальную копию и шлёт событие.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_page_reads_local_store_and_sync_pulls_github() {
    let e = env_full("merge", 3, json!({}), json!({ "github": "o/r" }));
    let d = e.desk.clone();
    // Поддельный gh: «hang» — висит, иначе отдаёт JSON по команде.
    let bin = e._tmp.path().join("fake-gh");
    std::fs::create_dir_all(&bin).unwrap();
    let mode = bin.join("mode");
    std::fs::write(&mode, "hang").unwrap();
    let script = format!(
        "#!/bin/sh\nif [ \"$(cat {m})\" = hang ]; then sleep 3; exit 1; fi\ncase \"$1\" in\n  issue) echo '[{{\"number\":7,\"title\":\"Баг из GitHub\",\"state\":\"OPEN\",\"url\":\"u\",\"labels\":[],\"updatedAt\":\"2026-11-01T00:00:00Z\",\"body\":\"\"}}]' ;;\n  *) echo '[]' ;;\nesac\n",
        m = mode.display()
    );
    std::fs::write(bin.join("gh"), script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let old = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{old}", bin.display()));
    let project = d.config().projects[0].clone();
    engine::create_task(&d, "mega", new_task("своя")).await.unwrap();
    let started = std::time::Instant::now();
    let page = crate::work_sync::page(&d, &project, true).await.unwrap();
    assert!(started.elapsed() < Duration::from_millis(1000), "страница ждала gh: {:?}", started.elapsed());
    assert!(page.tasks.iter().any(|t| t.title == "своя"));
    // Фоновая синхронизация с висящим gh кончилась ошибкой — копия пустая, ошибка видна.
    for _ in 0..100 {
        if crate::work_sync::load_external(&d.paths.data_dir, "mega").error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(crate::work_sync::load_external(&d.paths.data_dir, "mega").error.is_some());
    tokio::time::sleep(Duration::from_millis(300)).await;
    // gh снова отвечает: синхронизация кладёт issue в копию и шлёт событие.
    std::fs::write(&mode, "ok").unwrap();
    let mut rx = d.bus.subscribe();
    crate::work_sync::rebuild(&d, &project, true).await;
    let ext = crate::work_sync::load_external(&d.paths.data_dir, "mega");
    assert_eq!(ext.issues.len(), 1);
    assert!(ext.synced_at.is_some() && ext.error.is_none());
    let mut got = false;
    while let Ok(ev) = rx.try_recv() {
        got |= matches!(ev, crate::types::DeskEvent::TasksChanged { project: Some(ref p), .. } if p == "mega");
    }
    assert!(got, "событие tasks-changed");
    std::fs::write(&mode, "hang").unwrap();
    let started = std::time::Instant::now();
    let page = crate::work_sync::page(&d, &project, false).await.unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(page.tasks.iter().any(|t| t.title == "Баг из GitHub"), "issue из локальной копии");
    assert_eq!(page.github_synced_at, ext.synced_at);
}

/// Одна задача — один вид: список задач, подробности и доска отдают одинаковые колонку, фазу,
/// номер и процент. Задача из agtx с веткой, коммитами и открытым PR (копия GitHub) — не «≈25 %
/// по фазе», а по вехам (≥ 60 %), и так же везде.
#[tokio::test]
async fn list_detail_and_board_agree_for_imported_task() {
    let e = env_full("merge", 3, json!({}), json!({ "github": "o/r" }));
    let d = e.desk.clone();
    let repo = e.repo.to_string_lossy().into_owned();
    // Как у настоящего репозитория: origin с рабочей веткой (от неё снимок git считает «впереди»).
    let origin = e._tmp.path().join("origin.git");
    git(e._tmp.path(), &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&e.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&e.repo, &["push", "-q", "origin", "main"]);
    git(&e.repo, &["fetch", "-q", "origin"]);
    git(&e.repo, &["checkout", "-q", "-b", "feat/work"]);
    for n in 0..5 {
        std::fs::write(e.repo.join(format!("w{n}.txt")), "w\n").unwrap();
        git(&e.repo, &["add", "."]);
        git(&e.repo, &["commit", "-q", "-m", &format!("work {n}")]);
    }
    git(&e.repo, &["checkout", "-q", "main"]);
    let ext = crate::work_sync::External {
        prs: vec![crate::types::GithubPr {
            number: 351, title: "Работа".into(), state: "OPEN".into(), url: "https://gh/pull/351".into(), branch: "feat/work".into(), is_draft: false,
            review_decision: None, updated_at: "t".into(), merged_at: None, closes: vec![], body: String::new(),
        }],
        synced_at: Some("2026-11-12T00:00:00Z".into()),
        ..Default::default()
    };
    let p = crate::work_sync::external_path(&d.paths.data_dir, "mega");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, serde_json::to_string(&ext).unwrap()).unwrap();
    let wt_dir = e.repo.join(".agtx/worktrees/w");
    std::fs::create_dir_all(&wt_dir).unwrap();
    d.board
        .update("mega", |b| {
            b.tasks.push(Task {
                id: "w".into(), title: "Из agtx".into(), status: "running".into(), phase_status: Some("exited".into()), repo: Some(repo.clone()),
                branch: Some("feat/work".into()), worktree: Some(wt_dir.to_string_lossy().into_owned()), pr_number: Some(351),
                agtx_ref: Some("a-w".into()), source: "agtx".into(), ..Task::default()
            });
            b.ensure_numbers();
        })
        .unwrap();
    let project = d.config().projects[0].clone();
    // Ветки — из снимка git, который собирает фон.
    crate::work_sync::rebuild(&d, &project, false).await;

    let check = |label: &str, want_min: u8| {
        let d = d.clone();
        let project = project.clone();
        let label = label.to_string();
        async move {
            let page = crate::work_sync::page(&d, &project, false).await.unwrap();
            let list = crate::work_sync::board_task(&page, "w").unwrap().clone();
            let detail = crate::work_tasks::get_work_task(&d, &project, &list.key, false).await.unwrap();
            let board = engine::board_json(&d, "mega").await.unwrap();
            let bt = board["tasks"].as_array().unwrap().iter().find(|t| t["id"] == "w").unwrap().clone();
            let bp = engine::progress(&d, "mega")["w"].percent;
            for (name, t) in [("список", &list), ("подробности", &detail.task)] {
                let m = t.board.as_ref().unwrap_or_else(|| panic!("{label}: {name} без отметки доски"));
                assert_eq!(t.source, crate::types::WorkSource::Board, "{label}: {name}");
                assert!(t.agtx.is_none(), "{label}: {name}: без формы agtx");
                assert_eq!(m.status, bt["status"].as_str().unwrap(), "{label}: {name}: колонка");
                assert_eq!(m.phase.as_deref(), bt["phaseStatus"].as_str(), "{label}: {name}: фаза");
                assert_eq!(m.number, bt["number"].as_u64().unwrap(), "{label}: {name}: номер");
                assert_eq!(m.percent, bp, "{label}: {name}: процент как на доске");
                assert_eq!(t.readiness.percent, u32::from(bp), "{label}: {name}: шкала готовности");
                assert_eq!(t.status_label, list.status_label, "{label}: {name}: подпись");
                assert_eq!(m.agtx_id.as_deref(), Some("a-w"), "номер agtx — вторичная отметка");
                assert_eq!(t.pr.as_ref().map(|p| p.number), Some(351), "PR из копии GitHub");
            }
            assert!(bp >= want_min, "{label}: {bp} %: {:?}", list.readiness.steps);
            (list, detail)
        }
    };
    let (list, detail) = check("вехи", 60).await;
    assert_eq!(list.readiness.percent, 67, "план, ветка, коммиты, PR открыт; не влито");
    let text = serde_json::to_string(&detail).unwrap();
    assert!(!text.contains("agtx #") && !text.contains("Окно агента") && !text.contains("доске agtx"), "{text}");
    assert!(detail.task.readiness.steps.iter().all(|s| !s.detail.contains("запушено")), "своя доска не пушит");
    assert!(detail.task.readiness.next.as_deref().unwrap().contains("Вернуть в работу"));
    assert_eq!(detail.history.as_ref().map(Vec::len), Some(0));
    assert_eq!(detail.commits.values().map(Vec::len).sum::<usize>(), 5);

    // Транскрипт агента agtx на диске (список шагов) — выше вех, и тоже везде одинаково.
    let home = e._tmp.path();
    let dir = home.join(".claude/projects").join(crate::task_progress::encode_project_dir(&wt_dir.to_string_lossy()));
    std::fs::create_dir_all(&dir).unwrap();
    let todos = json!([
        { "content": "a", "status": "completed", "activeForm": "a" },
        { "content": "b", "status": "completed", "activeForm": "b" },
        { "content": "c", "status": "completed", "activeForm": "c" },
        { "content": "d", "status": "in_progress", "activeForm": "d" },
    ]);
    let line = json!({ "type": "assistant", "timestamp": "2026-11-12T00:00:00Z", "isSidechain": false,
        "message": { "role": "assistant", "stop_reason": "tool_use", "content": [{ "type": "tool_use", "id": "u1", "name": "TodoWrite", "input": { "todos": todos } }] } });
    std::fs::write(dir.join("s1.jsonl"), format!("{line}\n")).unwrap();
    // Фон своей доски: снимок задач и чтение транскриптов (здесь — вручную, один раз).
    crate::work_sync::observe_disk(&d, &["mega".to_string()]);
    d.work_sync.disk.refresh(chrono::Utc::now());
    assert_eq!(engine::progress(&d, "mega")["w"].source, "todos");
    check("транскрипт", 80).await;
}

// ---------- agtx → свои, MCP доски у куратора ----------

#[tokio::test]
async fn agtx_tasks_become_native_and_merged_ones_done() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let repo = e.repo.to_string_lossy().into_owned();
    // Ветка agtx, уже влитая в main; ветка с работой; PR, влитый по копии GitHub.
    git(&e.repo, &["branch", "feat/merged"]);
    git(&e.repo, &["checkout", "-q", "-b", "feat/work"]);
    std::fs::write(e.repo.join("w.txt"), "w\n").unwrap();
    git(&e.repo, &["add", "."]);
    git(&e.repo, &["commit", "-q", "-m", "work"]);
    git(&e.repo, &["checkout", "-q", "main"]);
    let ext = crate::work_sync::External {
        prs: vec![crate::types::GithubPr {
            number: 350, title: "Труба".into(), state: "MERGED".into(), url: "u".into(), branch: "feat/pr".into(), is_draft: false,
            review_decision: None, updated_at: "t".into(), merged_at: Some("t".into()), closes: vec![], body: String::new(),
        }],
        ..Default::default()
    };
    let p = crate::work_sync::external_path(&d.paths.data_dir, "mega");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, serde_json::to_string(&ext).unwrap()).unwrap();
    let origin = |id: &str| Some(store::AgtxOrigin { project_id: "mega".into(), task_id: id.into() });
    d.board
        .update("mega", |b| {
            for (id, branch, pr) in [("m", "feat/merged", None), ("w", "feat/work", None), ("p", "feat/pr", Some(350))] {
                b.tasks.push(Task { id: id.into(), title: id.into(), status: "running".into(), repo: Some(repo.clone()), branch: Some(branch.into()), pr_number: pr, agtx: origin(&format!("a-{id}")), ..Task::default() });
            }
        })
        .unwrap();
    assert_eq!(super::migrate::adopt_agtx(&d, "mega").await, 3);
    let b = d.board.get("mega");
    let t = |id: &str| b.task(id).unwrap().clone();
    assert_eq!(t("m").status, "done", "ветка уже в main");
    assert_eq!(t("p").status, "done", "PR влит");
    let w = t("w");
    assert_eq!((w.status.as_str(), w.phase_status.as_deref(), w.agtx.is_none()), ("running", Some("exited"), true));
    assert_eq!(w.agtx_ref.as_deref(), Some("a-w"));
    assert!(b.dormant(&w).unwrap().contains("из agtx"));
    // Теперь задача своя: переходы разрешены, «Вернуть в работу» продолжает в её ветке.
    engine::move_task(&d, "mega", "w", "resume", true).await.unwrap();
    settle().await;
    let w = task(&e, "w");
    assert_eq!(w.branch.as_deref(), Some("feat/work"));
    assert!(std::path::Path::new(w.worktree.as_deref().unwrap()).join("w.txt").exists(), "worktree на ветке agtx");
}

#[tokio::test]
async fn curator_without_board_mcp_restarts_with_same_conversation() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let s0 = session::ensure_curator(&d, "mega", None).await.unwrap();
    // Разговор куратора поднят без MCP доски (как после «Продолжить» чужим путём).
    let st = {
        let mut list = e.fake.sessions.lock().unwrap();
        let s = list.iter_mut().find(|s| s.id == s0.id).unwrap();
        s.mcp = vec![McpServerStatus { name: "other".into(), status: "connected".into() }];
        s.clone()
    };
    e.fake.emit(&s0.id, SessionEvent::State { state: st });
    settle().await;
    let created = e.fake.created.lock().unwrap().clone();
    assert_eq!(created.len(), 2, "перезапуск");
    assert_eq!(created[1].resume.as_deref(), Some(format!("sdk-{}", s0.id).as_str()), "тот же разговор");
    assert!(created[1].setup.mcp_configs.iter().any(|c| c.contains("board-mcp")), "с MCP доски");
    assert!(created[1].setup.disallowed_tools.iter().any(|t| t == "mcp__agtx"), "без agtx");
    assert!(!created[1].setup.append.contains("agtx"));
    assert!(e.fake.notices.lock().unwrap().iter().any(|(_, t)| t.contains("перезапущен")));
    let cur = d.board.get("mega").curator.clone();
    assert_ne!(cur.session_id.as_deref(), Some(s0.id.as_str()));
}

// ---------- автопуть: задача сама до Done ----------

/// Подождать (до 5 с), пока задача не придёт в состояние.
pub(crate) async fn wait_task(e: &Env, id: &str, ok: impl Fn(&Task) -> bool) {
    for _ in 0..100 {
        settle().await;
        if ok(&task(e, id)) {
            return;
        }
    }
}

/// Сессия агента задачи сейчас.
pub(crate) fn sid(e: &Env, id: &str) -> String {
    task(e, id).session_id.unwrap()
}

/// Агент «сделал работу»: коммит в worktree задачи.
pub(crate) fn commit_in_worktree(e: &Env, id: &str, file: &str, text: &str) {
    let wt = PathBuf::from(task(e, id).worktree.unwrap());
    std::fs::write(wt.join(file), text).unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "работа"]);
}

#[tokio::test]
async fn auto_path_goes_to_done_without_owner() {
    let e = env_auto("merge");
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("сама")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let s = sid(&e, &t.id);
    e.fake.finish_turn(&s, "план: шаги 1-2");
    settle().await;
    assert_eq!(task(&e, &t.id).status, "running", "план → Running сама");
    assert!(e.fake.sent_to(&s).iter().any(|m| m.contains(&d.config().board.short_prompts.running)));
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    e.fake.finish_turn(&s, "сделано");
    settle().await;
    assert_eq!(task(&e, &t.id).status, "review", "работа → Review сама");
    assert!(e.fake.sent_to(&s).iter().any(|m| m.contains("ИТОГ: готово")), "в фазе ревью — вердикт");
    e.fake.finish_turn(&s, "Проверки прошли.\nИТОГ: готово");
    wait_task(&e, &t.id, |t| t.status == "done").await;
    let done = task(&e, &t.id);
    assert_eq!(done.status, "done", "ревью «готово» → влита и в Done: {:?} {:?}", done.blocked_reason, done.history.iter().rev().take(5).collect::<Vec<_>>());
    assert!(e.repo.join("b.txt").exists(), "ветка влита в main");
    assert!(done.worktree.is_none(), "worktree убран");
    assert!(done.history.iter().any(|h| h.text.contains("(сама)")));
}

/// Дождаться `/compact` в сессии `s` (n-го по счёту).
async fn wait_compact_sent(e: &Env, s: &str, n: usize) {
    for _ in 0..200 {
        settle().await;
        if e.fake.sent_to(s).iter().filter(|m| m.starts_with("/compact")).count() >= n {
            return;
        }
    }
    panic!("нет /compact №{n}: {:?}", e.fake.sent_to(s));
}

#[tokio::test]
async fn agent_compaction_at_phase_boundary_keeps_auto_path() {
    let e = env_auto("merge");
    // Отметки `/compact` общие на процесс (по id сессии) — свои id, чтобы не пересечься с тестами куратора.
    *e.fake.prefix.lock().unwrap() = "compact-agent-".into();
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("сжатие")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let s = sid(&e, &t.id);
    // План готов, контекст 180k из 200k: перед фазой Running — `/compact` с учётом плана.
    e.fake.set_context(&s, 180_000);
    e.fake.finish_turn(&s, "план: шаги 1-2");
    wait_compact_sent(&e, &s, 1).await;
    let sent = e.fake.sent_to(&s);
    assert!(!sent.last().unwrap().contains(&d.config().board.prompts.running), "фаза ждёт конца сжатия");
    // Итог сжатия — не фаза: статус и фаза не сдвигаются, отчёт не меняется.
    e.fake.finish_compact(&s);
    settle().await;
    let tk = task(&e, &t.id);
    assert_eq!(tk.status, "running");
    assert_eq!(tk.phase_status.as_deref(), Some("working"), "сжатие не закончило фазу");
    assert_eq!(tk.last_report.as_deref(), Some("план: шаги 1-2"));
    for _ in 0..50 {
        settle().await;
        if e.fake.sent_to(&s).last().is_some_and(|m| m.contains(&d.config().board.short_prompts.running)) {
            break;
        }
    }
    let phase_msg = e.fake.sent_to(&s).last().cloned().unwrap();
    assert!(phase_msg.contains(&d.config().board.short_prompts.running), "{phase_msg}");
    assert!(phase_msg.contains("[S.L.V.S. — передача дел]") && phase_msg.contains("контекст сжат"), "после сжатия — передача дел: {phase_msg}");
    assert!(phase_msg.contains("## Задача") || phase_msg.contains("#"), "{phase_msg}");
    // Дальше — снова сжатие перед Review, и автопуть доходит до Done.
    commit_in_worktree(&e, &t.id, "c.txt", "c\n");
    e.fake.set_context(&s, 190_000);
    e.fake.finish_turn(&s, "сделано");
    wait_compact_sent(&e, &s, 2).await;
    assert_eq!(task(&e, &t.id).status, "review");
    e.fake.finish_compact(&s);
    for _ in 0..50 {
        settle().await;
        if e.fake.sent_to(&s).last().is_some_and(|m| m.contains("ИТОГ: готово")) {
            break;
        }
    }
    assert!(e.fake.sent_to(&s).last().unwrap().contains("ИТОГ: готово"));
    e.fake.finish_turn(&s, "Проверки прошли.\nИТОГ: готово");
    wait_task(&e, &t.id, |t| t.status == "done").await;
    assert_eq!(task(&e, &t.id).status, "done", "{:?}", task(&e, &t.id).blocked_reason);
    assert!(e.repo.join("c.txt").exists());
}

#[tokio::test]
async fn auto_review_not_ready_returns_to_running_and_conflict_goes_to_agent() {
    let e = env_auto("merge");
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("с конфликтом")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let s = sid(&e, &t.id);
    commit_in_worktree(&e, &t.id, "a.txt", "из задачи\n");
    e.fake.finish_turn(&s, "сделал");
    settle().await;
    assert_eq!(task(&e, &t.id).status, "review");
    // Ревью «не готово» — обратно в Running с причиной.
    e.fake.finish_turn(&s, "ИТОГ: не готово — тесты падают");
    settle().await;
    let back = task(&e, &t.id);
    assert_eq!((back.status.as_str(), back.review_rounds), ("running", 1));
    assert!(e.fake.sent_to(&s).iter().any(|m| m.contains("не готово — тесты падают")));
    e.fake.finish_turn(&s, "починил");
    settle().await;
    // Пока шло ревью, в main поменяли тот же файл — слияние даст конфликт.
    std::fs::write(e.repo.join("a.txt"), "из main\n").unwrap();
    git(&e.repo, &["commit", "-q", "-am", "main"]);
    e.fake.finish_turn(&s, "ИТОГ: готово");
    wait_task(&e, &t.id, |t| t.merge_attempts > 0).await;
    let c = task(&e, &t.id);
    assert_eq!((c.status.as_str(), c.merge_attempts), ("running", 1), "конфликт — агенту");
    assert!(e.fake.sent_to(&s).iter().any(|m| m.contains("Слияние ветки задачи") && m.contains("git merge")));
    // Ещё раз «готово», конфликт остался — попытки кончились (autoMergeRetries: 1): встала.
    e.fake.finish_turn(&s, "сделал");
    settle().await;
    e.fake.finish_turn(&s, "ИТОГ: готово");
    wait_task(&e, &t.id, |t| t.phase_status.as_deref() == Some("blocked")).await;
    let stuck = task(&e, &t.id);
    assert_eq!(stuck.phase_status.as_deref(), Some("blocked"));
    assert!(stuck.blocked_reason.unwrap().contains("не влилась"));
    assert_eq!(std::fs::read_to_string(e.repo.join("a.txt")).unwrap(), "из main\n", "main не тронут");
}

#[tokio::test]
async fn auto_path_off_for_ask_policy_and_main_project() {
    let e = env_auto("ask");
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("вручную")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    e.fake.finish_turn(&sid(&e, &t.id), "план");
    settle().await;
    let t = task(&e, &t.id);
    assert_eq!((t.status.as_str(), t.phase_status.as_deref()), ("planning", Some("ready")), "ask — ждёт владельца");
    let mut ctx = engine::ctx(&d, "mega").unwrap();
    ctx.git = crate::config::GitPolicy::Merge;
    assert!(engine::auto_on(&d, &ctx), "merge без своей настройки — по board.autoComplete");
    // Bothub — всегда вручную: его настройка autoComplete = false; у любого проекта она действует так же.
    ctx.work.auto_complete = Some(false);
    assert!(!engine::auto_on(&d, &ctx), "autoComplete: false — вручную");
    ctx.work.auto_complete = Some(true);
    ctx.git = crate::config::GitPolicy::Ask;
    assert!(!engine::auto_on(&d, &ctx), "git ask — вручную при любом autoComplete");
    assert!(!d.config().main_project.auto_complete.unwrap_or(true), "у Bothub по умолчанию autoComplete: false");
    assert_eq!(super::prompts::review_verdict("ok\n**ИТОГ: готово**"), Some(Ok(())));
    assert_eq!(super::prompts::review_verdict("ИТОГ: не готово — нет тестов"), Some(Err("нет тестов".into())));
    assert_eq!(super::prompts::review_verdict("всё хорошо"), None);
}

// ---------- разрешения агентов: сначала куратор ----------

/// Запрос разрешения агента задачи `task` (сессия `session`).
fn permit(id: &str, session: &str, task: Option<&str>, tool: &str, detail: &str, dangerous: bool) -> ApprovalRequest {
    ApprovalRequest {
        request_id: id.into(),
        session_id: session.into(),
        project_id: "mega".into(),
        task_key: task.map(session::task_key),
        session_title: "Задача · x".into(),
        tool_name: tool.into(),
        what: format!("{tool}: {detail}"),
        url: "#/p/mega".into(),
        tag: format!("perm:{session}"),
        model: None,
        dangerous,
        detail: detail.into(),
        ..Default::default()
    }
}

/// Проект с автопутём, задача запущена, куратор поднят; `minutes` — `curatorPermitMinutes`.
async fn permits_env(git_policy: &str, minutes: f64) -> (Env, String, String, String) {
    let e = env_board(git_policy, 3, json!({}), json!({}), json!({ "autoComplete": false, "curatorPermitMinutes": minutes }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("разрешения")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap().id;
    let agent = sid(&e, &t.id);
    (e, t.id, agent, cur)
}

#[test]
fn permit_route_safe_task_requests_to_curator() {
    use super::permits::{route, Route};
    let e = env_with("merge", 3);
    let cfg = &e.desk.config().board;
    let ctx = engine::ctx(&e.desk, "mega").unwrap();
    let safe = permit("p1", "s0", Some("t1"), "Edit", "/home/u/Gearsmiths/scripts/main.gd", false);
    assert_eq!(route(cfg, Some(&ctx), &safe), Route::Curator { task: "t1".into() });
    // Опасное, вопросы и план агента задачи — тоже куратору; сам куратор и чаты без задачи — владельцу.
    assert_eq!(route(cfg, Some(&ctx), &permit("p2", "s0", Some("t1"), "Bash", "sudo ls", true)), Route::Curator { task: "t1".into() });
    assert_eq!(route(cfg, Some(&ctx), &permit("p3", "s0", Some("t1"), "AskUserQuestion", "?", false)), Route::Curator { task: "t1".into() });
    assert_eq!(route(cfg, Some(&ctx), &permit("p4", "s0", Some("t1"), "ExitPlanMode", "план", false)), Route::Curator { task: "t1".into() });
    assert_eq!(route(cfg, Some(&ctx), &permit("p5", "s1", None, "Edit", "/x", false)), Route::Owner);
    // Git ask: команды — куратору, публикация в git — владельцу; имя проекта не важно.
    let mut ask = ctx.clone();
    ask.git = crate::config::GitPolicy::Ask;
    assert_eq!(route(cfg, Some(&ask), &safe), Route::Curator { task: "t1".into() });
    let mut main = ask.clone();
    main.id = crate::projects::MAIN_PROJECT.into();
    assert_eq!(route(cfg, Some(&main), &safe), Route::Curator { task: "t1".into() });
    let cmd = |c: &str| permit("b", "s0", Some("t1"), "Bash", c, false);
    assert_eq!(route(cfg, Some(&main), &cmd("cargo test && npm run lint")), Route::Curator { task: "t1".into() });
    assert_eq!(route(cfg, Some(&main), &cmd("git stash push -m x")), Route::Curator { task: "t1".into() });
    for c in ["git push origin feat", "cd api && git push", "git -C /r/acme-api push -u origin x", "gh pr create --fill", "gh pr merge 12"] {
        assert_eq!(route(cfg, Some(&main), &cmd(c)), Route::Owner, "{c}");
        assert_eq!(route(cfg, Some(&ask), &cmd(c)), Route::Owner, "{c}");
    }
    // Выключено в конфиге, нет доски — владельцу.
    // У merge-проекта push решает автопуть, а не этот фильтр.
    assert_eq!(route(cfg, Some(&ctx), &cmd("git push origin feat")), Route::Curator { task: "t1".into() });
    let mut off = cfg.clone();
    off.curator_permits = false;
    assert_eq!(route(&off, Some(&ctx), &safe), Route::Owner);
    assert_eq!(route(cfg, None, &safe), Route::Owner);
    assert_eq!(cfg.permit_timeout, Duration::from_secs(600), "по умолчанию 10 минут");
}

#[tokio::test]
async fn task_agent_roots_main_checkout_read_only() {
    let (e, id, _, _) = permits_env("merge", 10.0).await;
    let created = e.fake.created.lock().unwrap();
    let c = created.iter().find(|c| c.task_key.as_deref() == Some(session::task_key(&id).as_str())).unwrap();
    let repo = e.repo.to_string_lossy().into_owned();
    assert!(c.setup.read_only_roots.contains(&repo), "основное дерево — только чтение");
    assert!(!c.setup.trusted_roots.contains(&repo), "писать в основное дерево — не без вопроса");
    // Публикует панель: push и PR агента — вопрос и у merge-проекта.
    assert_eq!(c.setup.git_merge, Some(false));
}

#[tokio::test]
async fn curator_allows_and_denies_without_owner() {
    let (e, id, agent, cur) = permits_env("merge", 10.0).await;
    let d = e.desk.clone();
    super::permits::on_new(&d, permit("p1", &agent, Some(&id), "Edit", "/home/u/other/x.gd", false), "Mega".into()).await;
    settle().await;
    assert!(d.approvals.pending().is_empty(), "владельца не трогаем");
    let note = e.fake.sent_to(&cur).into_iter().find(|m| m.contains("p1")).expect("куратор разбужен заметкой");
    assert!(note.contains("answer_permission") && note.contains("/home/u/other/x.gd"), "{note}");
    assert!(task(&e, &id).blocked_reason.unwrap().contains("ждёт куратора"));
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    // Чужой номер задачи — отказ, запрос остаётся.
    assert!(call(&d, &curator, "answer_permission", json!({ "task_id": "nope", "request_id": "p1", "decision": "allow" })).await.is_err());
    let r = call(&d, &curator, "answer_permission", json!({ "task_id": format!("#{}", task(&e, &id).number), "request_id": "p1", "decision": "allow" })).await.unwrap();
    assert_eq!(r["decision"], "allow");
    {
        let answers = e.fake.answers.lock().unwrap();
        assert!(matches!(&answers[..], [(s, r, PermissionAnswer::Allow { .. })] if *s == agent && r == "p1"));
    }
    assert_eq!(task(&e, &id).phase_status.as_deref(), Some("working"));
    // Второй ответ на тот же запрос — уже решён.
    assert!(call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "p1", "decision": "deny" })).await.is_err());

    super::permits::on_new(&d, permit("p2", &agent, Some(&id), "Bash", "npm install -g x", false), "Mega".into()).await;
    call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "p2", "decision": "deny", "reason": "не ставь глобально" })).await.unwrap();
    assert!(matches!(&e.fake.answers.lock().unwrap()[1].2, PermissionAnswer::Deny { message: Some(m) } if m.contains("не ставь глобально")));
    assert!(d.approvals.pending().is_empty());
    assert!(d.board.permits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dangerous_and_questions_go_to_curator_escalated_and_timed_out_to_owner() {
    // 0.005 мин = 300 мс.
    let (e, id, agent, cur) = permits_env("merge", 0.005).await;
    let d = e.desk.clone();
    // Опасное — куратору с пометкой «ОПАСНО»; allow без причины не проходит, запрос ждёт дальше.
    super::permits::on_new(&d, permit("d1", &agent, Some(&id), "Bash", "sudo rm -rf /", true), "Mega".into()).await;
    assert!(d.approvals.get("d1").is_none(), "опасное — не владельцу напрямую");
    let note = e.fake.sent_to(&cur).into_iter().find(|m| m.contains("d1")).expect("куратор разбужен");
    assert!(note.contains("ОПАСНО") && note.contains("sudo rm -rf /"), "{note}");
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let err = call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "d1", "decision": "allow" })).await.unwrap_err();
    assert!(err.to_string().contains("причин"), "{err}");
    call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "d1", "decision": "deny", "reason": "нельзя" })).await.unwrap();
    // Вопрос агента — куратору; allow только с ответами, они уходят агенту.
    let q = ApprovalRequest { input: json!({ "questions": [{ "question": "Где хранить?", "options": [{ "label": "файл" }] }] }), ..permit("q1", &agent, Some(&id), "AskUserQuestion", "Где хранить?", false) };
    super::permits::on_new(&d, q, "Mega".into()).await;
    assert!(d.approvals.get("q1").is_none(), "вопрос — куратору");
    assert!(call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "q1", "decision": "allow" })).await.is_err(), "без answers — нет");
    call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "q1", "decision": "allow", "answers": { "Где хранить?": "файл" } })).await.unwrap();
    assert!(matches!(&e.fake.answers.lock().unwrap()[1].2, PermissionAnswer::Allow { answers: Some(a), .. } if a.get("Где хранить?").map(String::as_str) == Some("файл")));
    e.fake.answers.lock().unwrap().clear();
    // Куратор отдал владельцу.
    super::permits::on_new(&d, permit("e1", &agent, Some(&id), "Edit", "/x", false), "Mega".into()).await;
    assert!(d.approvals.get("e1").is_none());
    call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "e1", "decision": "escalate", "reason": "нужен владелец" })).await.unwrap();
    // Не срочное — в карточку «Нужны решения» (`decisions.rs`), после окна — владельцу.
    assert!(d.approvals.get("e1").is_some() || d.board.decisions.open().iter().any(|q| q.key() == "permit:e1" || q.key().ends_with("permit:e1")), "escalate — владельцу");
    // Куратор молчит — по таймауту владельцу.
    super::permits::on_new(&d, permit("t1", &agent, Some(&id), "Edit", "/y", false), "Mega".into()).await;
    assert!(d.approvals.get("t1").is_none());
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(d.approvals.get("t1").is_some() || d.board.decisions.open().iter().any(|q| q.key().ends_with("permit:t1")), "таймаут — владельцу");
    assert!(task(&e, &id).blocked_reason.unwrap().contains("владельца"));
    // Владелец ответил в чате сам — запрос снимается с куратора.
    super::permits::on_new(&d, permit("o1", &agent, Some(&id), "Edit", "/z", false), "Mega".into()).await;
    super::permits::forget(&d, "o1");
    assert!(call(&d, &curator, "answer_permission", json!({ "task_id": id, "request_id": "o1", "decision": "allow" })).await.is_err());
    assert!(e.fake.answers.lock().unwrap().is_empty(), "куратор никому не ответил");
}

#[tokio::test]
async fn ask_policy_and_curator_own_requests_go_to_owner() {
    let (e, id, agent, cur) = permits_env("ask", 10.0).await;
    let d = e.desk.clone();
    super::permits::on_new(&d, permit("a1", &agent, Some(&id), "Edit", "/x", false), "Mega".into()).await;
    assert!(d.approvals.get("a1").is_none() && d.board.permits.lock().unwrap().contains_key("a1"), "ask: команды — куратору");
    super::permits::on_new(&d, permit("a2", &agent, Some(&id), "Bash", "git push origin x", false), "Mega".into()).await;
    assert!(d.approvals.get("a2").is_some(), "ask: публикация — владельцу");
    let (e2, _, _, cur2) = permits_env("merge", 10.0).await;
    super::permits::on_new(&e2.desk, permit("c1", &cur2, None, "Edit", "/x", false), "Mega".into()).await;
    assert!(e2.desk.approvals.get("c1").is_some(), "запрос самого куратора — владельцу");
    let _ = cur;
}

// ---------- картинки и файлы: модель → владелец, агент → куратор → владелец ----------

fn png(path: &Path, w: u32, h: u32) {
    image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 200) as u8, (y % 200) as u8, 90])).save_with_format(path, image::ImageFormat::Png).unwrap();
}

#[tokio::test]
async fn show_image_report_files_and_forward_to_owner() {
    let e = env_with("merge", 5);
    let d = &e.desk;
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let a = call(d, &curator, "create_task", json!({ "title": "Скрин", "start": "running" })).await.unwrap()["id"].as_str().unwrap().to_string();
    let agent = Caller { project: "mega".into(), role: Role::Task(a.clone()), chat: None };
    // Инструменты есть у всех ролей.
    for tools in [mcp::curator_tools(), mcp::task_tools()] {
        assert!(tools.iter().any(|t| t["name"] == "show_image") && tools.iter().any(|t| t["name"] == "share_file"));
    }
    // Агент показывает скриншот из worktree — копия во вложениях, адрес для ленты.
    let wt = PathBuf::from(task(&e, &a).worktree.unwrap());
    let shot = wt.join("menu.png");
    png(&shot, 64, 40);
    let r = call(d, &agent, "show_image", json!({ "path": shot, "caption": "меню" })).await.unwrap();
    assert_eq!(r["shown"], "image");
    assert!(r["url"].as_str().unwrap().starts_with("/api/claude/uploads/mega/shared/"));
    // Вне корней (временная папка теста сама под /tmp — берём системный файл) — отказ.
    assert!(format!("{:#}", call(d, &agent, "show_image", json!({ "path": "/etc/passwd" })).await.unwrap_err()).contains("вне папок"));

    // Отчёт с файлами: куратор получает картинку блоком image и превью у пузыря.
    let cur = session::ensure_curator(d, "mega", None).await.unwrap();
    call(d, &agent, "report", json!({ "text": "готово, вот экран", "files": [shot] })).await.unwrap();
    settle().await;
    let msg = e.fake.messages.lock().unwrap().iter().rev().find(|(s, _)| *s == cur.id).map(|(_, m)| m.clone()).unwrap();
    assert!(msg.prompt.contains("готово, вот экран"));
    assert_eq!(msg.images.len(), 1);
    assert_eq!(msg.images[0].mime, "image/png");
    assert_eq!(msg.attachments.len(), 1);
    assert!(msg.attachments[0].image && msg.attachments[0].url.starts_with("/api/claude/uploads/mega/board/curator/"), "{:?}", msg.attachments);
    // Заметка — одной строкой: путь — после «Вложения:».
    let reported = msg.prompt.split("Вложения:").nth(1).unwrap().split_whitespace().find(|w| w.ends_with("menu.png")).unwrap().to_string();
    assert!(reported.contains("/board/curator/"), "{reported}");
    // Куратор пересылает владельцу тот же файл — без второй копии.
    let fwd = call(d, &curator, "show_image", json!({ "path": reported, "caption": "экран агента" })).await.unwrap();
    assert_eq!(fwd["path"].as_str().unwrap(), std::fs::canonicalize(&reported).unwrap().to_string_lossy());
    assert_eq!(fwd["url"].as_str().unwrap(), msg.attachments[0].url);

    // Картинка владельца агенту: блок image в сообщении, а не только путь.
    let up = crate::uploads::ensure_uploads_dir(&d.paths.data_dir, "mega").unwrap();
    let owner = up.join("owner.png");
    png(&owner, 8, 8);
    call(d, &curator, "send_to_task", json!({ "task_id": a, "message": "вот как надо", "attachments": [owner] })).await.unwrap();
    let sid = task(&e, &a).session_id.unwrap();
    let to_agent = e.fake.messages.lock().unwrap().iter().rev().find(|(s, _)| *s == sid).map(|(_, m)| m.clone()).unwrap();
    assert!(to_agent.prompt.contains("вот как надо"));
    assert_eq!(to_agent.images.len(), 1);
    assert_eq!(to_agent.attachments.len(), 1);

    // Ответ куратора на ask_curator со скриншотом — картинкой в результате вызова.
    let d2 = d.clone();
    let agent2 = agent.clone();
    let asking = tokio::spawn(async move { mcp::handle(&d2, &agent2, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "ask_curator", "arguments": { "text": "так?", "wait_secs": 5 } } })).await });
    settle().await;
    call(d, &curator, "send_to_task", json!({ "task_id": a, "message": "вот так", "attachments": [owner] })).await.unwrap();
    let res = asking.await.unwrap().unwrap();
    let content = res["result"]["content"].as_array().unwrap();
    assert!(content[0]["text"].as_str().unwrap().contains("вот так"));
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
}

#[tokio::test]
async fn chat_sessions_get_slvs_mcp_with_show_tools_only() {
    let e = env_with("merge", 5);
    let d = &e.desk;
    let setup = crate::app::session_setup(d, "mega").unwrap();
    let chat_file = setup.mcp_configs.iter().find(|f| f.ends_with("mega-chat.json")).cloned().expect("MCP slvs у чата");
    assert!(setup.allowed_tools.iter().any(|t| t == "mcp__slvs__show_image"));
    assert!(setup.append.contains("show_image"));
    assert!(setup.allowed_tools.iter().any(|t| t == "mcp__slvs__request_secret_file") && setup.append.contains("request_secret_file"));
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&chat_file).unwrap()).unwrap();
    let token = file["mcpServers"]["slvs"]["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
    let who = d.board.caller(&token).unwrap();
    assert_eq!(who.role, Role::Chat);
    // Токен чата стабилен: второй чат не отключает первый.
    assert_eq!(d.board.chat_token("mega"), token);
    let list = mcp::handle(d, &who, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap();
    let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    // Своя доска у проекта: чат её видит и делает с задачами то же, что кнопки (без удаления; `actions.rs`).
    assert_eq!(
        names,
        vec!["show_image", "share_file", "request_secret_file", "list_tasks", "get_task", "create_task", "start_task", "move_task", "open_pr", "cancel_task", "set_priority", "freeze_task"]
    );
    assert!(call(d, &who, "list_tasks", json!({})).await.is_ok());
    assert!(call(d, &who, "move_task", json!({ "task_id": "x", "action": "move_to_planning" })).await.is_err(), "нет такой задачи");
    assert!(call(d, &who, "delete_task", json!({ "task_id": "x" })).await.is_err());
    let shot = e.repo.join("chat.png");
    png(&shot, 4, 4);
    assert_eq!(call(d, &who, "show_image", json!({ "path": shot })).await.unwrap()["shown"], "image");
    // У куратора и агентов сервер `slvs` — доска, чатовый конфиг не подключается.
    session::ensure_curator(d, "mega", None).await.unwrap();
    let created = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(!created.setup.mcp_configs.iter().any(|f| f.ends_with("mega-chat.json")), "{:?}", created.setup.mcp_configs);
    assert!(created.setup.mcp_configs.iter().any(|f| f.ends_with("mega-curator.json")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shown_files_and_read_thumbnails_are_served() {
    let e = env_with("merge", 5);
    let d = &e.desk;
    let base = serve(d).await;
    let http = reqwest::Client::new();
    let shot = e.repo.join("big.png");
    png(&shot, 2000, 100);
    let who = Caller { project: "mega".into(), role: Role::Chat, chat: None };
    let r = call(d, &who, "show_image", json!({ "path": shot })).await.unwrap();
    for key in ["url", "preview"] {
        let res = http.get(format!("{base}{}", r[key].as_str().unwrap())).send().await.unwrap();
        assert_eq!(res.status(), 200, "{key}");
        assert_eq!(res.headers()["content-type"], "image/png");
    }
    // Вложения доски в подпапках тоже отдаются; выход наверх — нет.
    let up = crate::uploads::ensure_uploads_dir(&d.paths.data_dir, "mega").unwrap();
    std::fs::create_dir_all(up.join("board/x")).unwrap();
    std::fs::write(up.join("board/x/лог.txt"), "x").unwrap();
    let ok = http.get(format!("{base}/api/claude/uploads/mega/board/x/{}", crate::util::encode_uri_component("лог.txt"))).send().await.unwrap();
    assert_eq!(ok.status(), 200);
    assert_eq!(ok.headers()["content-disposition"], "attachment");
    for bad in ["/api/claude/uploads/mega/board/%2E%2E/%2E%2E/%2E%2E/etc/passwd", "/api/claude/uploads/mega/.hidden", "/api/claude/uploads/mega/board/../../x"] {
        assert_ne!(http.get(format!("{base}{bad}")).send().await.unwrap().status(), 200, "{bad}");
    }
    // Миниатюра `Read`: картинка проекта — да, не картинка и чужое — нет.
    let thumb = |p: &str| format!("{base}/api/claude/local-image?path={}", crate::util::encode_uri_component(p));
    assert_eq!(http.get(thumb(shot.to_str().unwrap())).send().await.unwrap().status(), 200);
    assert_eq!(http.get(thumb(e.repo.join("a.txt").to_str().unwrap())).send().await.unwrap().status(), 404);
    assert_eq!(http.get(thumb("/etc/passwd")).send().await.unwrap().status(), 404);
}

// ---------- репозитории GitHub и GitLab в одном проекте ----------

#[tokio::test]
async fn project_with_github_and_gitlab_repos() {
    use super::gitops;
    use super::permits::{route, Route};
    use crate::config::HostKind;
    let tmp_gl = tempfile::tempdir().unwrap();
    let gl = tmp_gl.path().join("web");
    std::fs::create_dir_all(&gl).unwrap();
    git(&gl, &["init", "-q", "-b", "main"]);
    std::fs::write(gl.join("b.txt"), "b\n").unwrap();
    git(&gl, &["add", "."]);
    git(&gl, &["commit", "-q", "-m", "init"]);
    // Без настройки хостинг узнаётся по origin.
    git(&gl, &["remote", "add", "origin", "git@gitlab.example.com:g/sub/web.git"]);
    let dir = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let e = env_conf("ask", 3, json!({}), json!({}), json!({ "autoComplete": false }), json!({}));
    let api = dir(&e.repo);
    // Пересобрать проект `mega` с двумя репозиториями: GitHub и свой GitLab; по умолчанию — web.
    let raw = json!({ "projects": [{ "id": "mega", "name": "Mega", "git": "ask", "defaultRepo": "web", "claude": { "cwd": api },
        "repos": [{ "name": "api", "path": api, "host": "github", "url": "https://github.com/o/api" },
                  { "name": "web", "path": dir(&gl), "host": "gitlab", "url": "https://gitlab.example.com/g/sub/web.git" }] }] });
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[raw]), &crate::config::tests::fake_env(e._tmp.path()), e._tmp.path()).unwrap();
    let p = cfg.project("mega").unwrap();
    assert_eq!(p.repo_list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["web", "api"], "defaultRepo — первым");
    assert_eq!(p.github.as_deref(), Some("o/api"), "issues GitHub — по репозиторию GitHub");
    let ctx = super::project_ctx(&cfg, "mega").unwrap();
    assert_eq!(ctx.default_repo().map(|r| r.0.as_str()), Some("web"));
    let web = ctx.remote(&dir(&gl)).unwrap();
    assert_eq!((web.kind, web.host.as_str(), web.path.as_str()), (HostKind::Gitlab, "gitlab.example.com", "g/sub/web"));
    assert_eq!(ctx.remote(&api).unwrap().kind, HostKind::Github);
    assert_eq!(ctx.repo("api").map(|r| r.1.as_str()), Some(api.as_str()));

    // Задачи на каждом репозитории: `repo` в create_task — имя из списка.
    let d = Desk::new(e.desk.paths.clone(), cfg.clone(), e.desk.env.clone());
    d.set_claude(e.fake.clone());
    let d = Arc::new(d);
    for (name, path) in [("api", api.clone()), ("web", dir(&gl))] {
        let t = engine::create_task(&d, "mega", engine::NewTask { repo: Some(name.into()), ..new_task(name) }).await.unwrap();
        assert_eq!((t.repo_name.as_deref(), t.repo.as_deref()), (Some(name), Some(path.as_str())));
    }
    let t = engine::create_task(&d, "mega", new_task("без репозитория")).await.unwrap();
    assert!(t.repo.is_none() || t.repo.as_deref() == Some(dir(&gl).as_str()));
    assert!(engine::create_task(&d, "mega", engine::NewTask { repo: Some("nope".into()), ..new_task("x") }).await.is_err());

    // Публикация при git ask — владельцу и для gh, и для glab; обычные команды — куратору.
    let bc = &d.config().board;
    let cmd = |c: &str| permit("g", "s0", Some("t1"), "Bash", c, false);
    for c in ["gh pr create --fill", "glab mr create --fill --yes", "cd web && glab mr merge 3 --yes", "git push -u origin feat"] {
        assert_eq!(route(bc, Some(&ctx), &cmd(c)), Route::Owner, "{c}");
    }
    for c in ["glab mr view 3", "cargo test"] {
        assert_eq!(route(bc, Some(&ctx), &cmd(c)), Route::Curator { task: "t1".into() }, "{c}");
    }

    // PR/MR — нужным инструментом: по настройке репозитория, без неё — по origin.
    assert_eq!(gitops::remote_kind(&gl, Some(web)).await, HostKind::Gitlab);
    assert_eq!(gitops::remote_kind(&gl, None).await, HostKind::Gitlab);
    assert_eq!(gitops::remote_kind(&e.repo, None).await, HostKind::Github, "без origin — GitHub, как раньше");
    let (prog, args) = gitops::pr_command(HostKind::Gitlab, "main", "1-x", "T", "B");
    assert_eq!(prog, "glab");
    assert_eq!(args, ["mr", "create", "--source-branch", "1-x", "--target-branch", "main", "--title", "T", "--description", "B", "--yes"]);
    let (prog, args) = gitops::pr_command(HostKind::Github, "main", "1-x", "T", "B");
    assert_eq!(prog, "gh");
    assert_eq!(args, ["pr", "create", "--base", "main", "--head", "1-x", "--title", "T", "--body", "B"]);
    // Нет программы — понятная ошибка, а не молчаливый пропуск.
    let err = gitops::run("glab-not-installed-slvs", &gl, &["mr", "create"], Duration::from_secs(5)).await.unwrap_err();
    assert!(format!("{err:#}").contains("glab-not-installed-slvs не установлен"), "{err:#}");
    // При git ask панель PR/MR сама не открывает.
    let t = d.board.get("mega").tasks[0].clone();
    assert!(engine::open_pr(&d, "mega", &t.id).await.is_err());
}

#[test]
fn repo_remote_urls() {
    use crate::config::{HostKind, RepoRemote};
    let r = |u: &str| RepoRemote::parse(u, None).map(|r| (r.kind, r.host, r.path));
    assert_eq!(r("https://github.com/o/x.git"), Some((HostKind::Github, "github.com".into(), "o/x".into())));
    assert_eq!(r("git@github.com:o/x.git"), Some((HostKind::Github, "github.com".into(), "o/x".into())));
    assert_eq!(r("https://gitlab.com/g/sub/x"), Some((HostKind::Gitlab, "gitlab.com".into(), "g/sub/x".into())));
    assert_eq!(r("ssh://git@gitlab.corp.ru:2222/g/x.git"), Some((HostKind::Gitlab, "gitlab.corp.ru".into(), "g/x".into())));
    assert_eq!(RepoRemote::parse("https://git.corp.ru/g/x", Some(HostKind::Gitlab)).unwrap().kind, HostKind::Gitlab);
    assert_eq!(r("/local/path"), None);
    assert_eq!(r(""), None);
}

/// Проект только с `reposRoot` (сама папка не git): репозитории — git-папки первого уровня
/// (без `ignoreRepos`, по имени), у проекта есть доска; явный `repos` главнее.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_repos_from_repos_root() {
    let e = env_with("ask", 3);
    let root = e._tmp.path().join("work");
    for name in ["b-web", "a-api", "skip"] {
        let r = root.join(name);
        std::fs::create_dir_all(&r).unwrap();
        git(&r, &["init", "-q", "-b", "main"]);
    }
    std::fs::create_dir_all(root.join("docs")).unwrap();
    let dir = |p: &Path| p.to_string_lossy().into_owned();
    let build = |project: Value| {
        let raw = json!({ "board": { "engine": "native" }, "ignoreRepos": ["skip"], "projects": [project] });
        crate::config::build_config(&crate::config::merge_layers(&[raw]), &crate::config::tests::fake_env(e._tmp.path()), e._tmp.path()).unwrap()
    };
    let cfg = build(json!({ "id": "mega", "name": "Mega", "reposRoot": dir(&root) }));
    let p = cfg.project("mega").unwrap();
    assert_eq!(p.repo_list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["a-api", "b-web"]);
    assert_eq!(p.claude.cwd, dir(&root), "рабочая папка — сама reposRoot");
    let ctx = super::project_ctx(&cfg, "mega").expect("доска есть");
    assert_eq!(ctx.repos.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["a-api", "b-web"]);
    // Явный `repos` главнее папки.
    let cfg2 = build(json!({ "id": "mega", "name": "Mega", "reposRoot": dir(&root), "repos": [dir(&e.repo)] }));
    assert_eq!(cfg2.project("mega").unwrap().repos, vec![dir(&e.repo)]);
    // Папка без git-репозиториев — своё объяснение, без папки — прежнее.
    let empty = e._tmp.path().join("empty");
    std::fs::create_dir_all(empty.join("plain")).unwrap();
    let none = build(json!({ "id": "mega", "name": "Mega", "reposRoot": dir(&empty) }));
    assert!(super::project_ctx(&none, "mega").is_none());
    let why = super::no_board_reason(&none, "mega");
    assert!(why.contains("нет git-репозиториев") && why.contains(&dir(&empty)), "{why}");
    let bare = build(json!({ "id": "mega", "name": "Mega", "repos": [], "claude": { "cwd": dir(&empty) } }));
    let why_bare = super::no_board_reason(&bare, "mega");
    assert!(why_bare.contains("нет репозиториев") && !why_bare.contains("нет git-репозиториев"), "{why_bare}");
    // GET /api/p/mega/board — 200 у проекта только с reposRoot.
    let paths = crate::config::Paths { desk_root: e._tmp.path().into(), data_dir: e._tmp.path().join("data2"), web_dist: e._tmp.path().join("dist") };
    let d = Desk::new(paths, cfg, Arc::new(crate::config::tests::fake_env(e._tmp.path())));
    d.set_claude(Arc::new(Fake::default()));
    let base = serve(&d).await;
    let r = reqwest::get(format!("{base}/api/p/mega/board")).await.unwrap();
    assert_eq!(r.status(), 200);
    let board: Value = r.json().await.unwrap();
    assert_eq!(board["engine"], "native", "{board}");
}

/// Push базы после слияния — в remote из upstream базы (`main`), а не в `origin`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_base_goes_to_upstream_remote() {
    let e = env_with("merge", 3);
    let main_url = e._tmp.path().join("main.git");
    git(e._tmp.path(), &["init", "-q", "--bare", main_url.to_str().unwrap()]);
    let other = e._tmp.path().join("other.git");
    git(e._tmp.path(), &["init", "-q", "--bare", other.to_str().unwrap()]);
    git(&e.repo, &["remote", "add", "main", main_url.to_str().unwrap()]);
    git(&e.repo, &["push", "-q", "-u", "main", "main"]);
    git(&e.repo, &["remote", "add", "origin", other.to_str().unwrap()]);
    git(&e.repo, &["commit", "-q", "--allow-empty", "-m", "слияние"]);
    assert!(super::selfproj::push_base(&e.desk, "mega", "x", &e.repo, "main").await);
    assert_eq!(git(&main_url, &["rev-parse", "main"]), git(&e.repo, &["rev-parse", "HEAD"]));
    assert!(git(&other, &["for-each-ref"]).is_empty(), "в origin не пушили");
}
