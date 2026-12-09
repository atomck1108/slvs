#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use desk_claude::{
    ChatItem, ClaudeHost, ClaudeSetup, CreateSession, EnvSource, ManagerConfig, SessionEvent, SessionManager, SessionState,
};
use serde_json::Value;
use tokio::sync::mpsc;

pub struct TestHost {
    pub cwd: PathBuf,
    /// Режим «в рамках проекта — без вопросов»: папки проекта (пусто — выключен).
    pub trusted_roots: Vec<String>,
}

#[async_trait]
impl ClaudeHost for TestHost {
    fn claude_setup(&self, _project_id: &str, coordinator: bool) -> anyhow::Result<ClaudeSetup> {
        Ok(ClaudeSetup {
            cwd: self.cwd.display().to_string(),
            additional_directories: vec![],
            append: format!("Тестовый промпт; координатор: {coordinator}"),
            allowed_tools: vec!["mcp__agtx__list_projects".into()],
            disallowed_tools: vec!["Bash(git reset --hard*)".into()],
            trusted_roots: self.trusted_roots.clone(),
            read_only_roots: vec![],
            git_merge: None,
            trust_doubtful: false,
            mcp_configs: vec![],
            effort: None,
            non_claude_disallowed_tools: vec![],
            env: vec![],
            settings: None,
            limits: None,
        })
    }
}

pub struct Env {
    pub dir: tempfile::TempDir,
    pub manager: Arc<SessionManager>,
    pub log: PathBuf,
}

impl Env {
    pub fn new() -> Env {
        Self::with(vec![])
    }

    pub fn with(extra_env: Vec<(String, String)>) -> Env {
        Self::build(extra_env, false)
    }

    /// Проект с `autonomy: "project"`: папки проекта — рабочая папка теста.
    pub fn trusted() -> Env {
        Self::build(vec![], true)
    }

    fn build(extra_env: Vec<(String, String)>, trusted: bool) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log = dir.path().join("fake.log");
        let mut env = vec![
            ("FAKE_CLAUDE_LOG".to_string(), log.display().to_string()),
            ("ANTHROPIC_API_KEY".to_string(), "must-not-leak".to_string()),
            // Транскрипты поддельного CLI (`FAKE_CLAUDE_TRANSCRIPT=1`) — туда же, откуда панель читает историю.
            ("CLAUDE_CONFIG_DIR".to_string(), dir.path().join("claude").display().to_string()),
        ];
        env.extend(extra_env);
        let config = ManagerConfig {
            data_dir: dir.path().join("data"),
            executable: PathBuf::from(env!("CARGO_BIN_EXE_fake-claude")),
            default_model: None,
            env: EnvSource::Fixed(env),
            claude_config_dir: dir.path().join("claude"),
            loop_guard: Default::default(),
            send_during_turn: Default::default(),
            failover_retries: desk_claude::failover::DEFAULT_RETRIES,
            context_limits: Default::default(),
        };
        let trusted_roots = if trusted { vec![work.display().to_string()] } else { vec![] };
        let manager = SessionManager::new(config, Arc::new(TestHost { cwd: work, trusted_roots }));
        Env { dir, manager, log }
    }

    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub async fn create(&self) -> SessionState {
        self.manager
            .create(CreateSession { project_id: "gearsmiths".into(), title: "Тест".into(), ..Default::default() })
            .await
            .unwrap()
    }

    /// Все JSON-строки, что получил поддельный claude (первая — argv).
    pub fn log_lines(&self) -> Vec<Value> {
        read_log(&self.log)
    }

    /// Ответы хоста на запросы CLI (`control_response`).
    pub fn responses(&self) -> Vec<Value> {
        self.log_lines().into_iter().filter(|v| v["type"] == "control_response").map(|v| v["response"].clone()).collect()
    }
}

pub fn read_log(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Читает события, пока `pred` не вернёт true; паника по таймауту.
pub async fn until(rx: &mut mpsc::UnboundedReceiver<SessionEvent>, what: &str, mut pred: impl FnMut(&SessionEvent) -> bool) -> SessionEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(ev)) => {
                if pred(&ev) {
                    return ev;
                }
            }
            Ok(None) => panic!("канал закрыт, а не дождались: {what}"),
            Err(_) => panic!("таймаут: {what}"),
        }
    }
}

pub async fn until_item(rx: &mut mpsc::UnboundedReceiver<SessionEvent>, what: &str, mut pred: impl FnMut(&ChatItem) -> bool) -> ChatItem {
    match until(rx, what, |ev| matches!(ev, SessionEvent::Item { item } if pred(item))).await {
        SessionEvent::Item { item } => item,
        _ => unreachable!(),
    }
}

pub async fn until_state(
    rx: &mut mpsc::UnboundedReceiver<SessionEvent>,
    what: &str,
    mut pred: impl FnMut(&SessionState) -> bool,
) -> SessionState {
    match until(rx, what, |ev| matches!(ev, SessionEvent::State { state } if pred(state))).await {
        SessionEvent::State { state } => state,
        _ => unreachable!(),
    }
}

pub async fn wait_log(log: &Path, what: &str, mut pred: impl FnMut(&Value) -> bool) -> Value {
    for _ in 0..500 {
        if let Some(v) = read_log(log).into_iter().find(|v| pred(v)) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("в логе нет: {what}");
}
