//! Против настоящего `claude` (нужен вход в Claude Code; тратит немного токенов, модель haiku).
//! Запуск: `cargo test -p desk-claude --test real_cli -- --ignored --nocapture`.
//! `DESK_CLAUDE_REAL=/путь/к/claude` — свой бинарник (иначе ищется как в панели).

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use desk_claude::{
    find_claude, ChatItem, CreateSession, EnvSource, ManagerConfig, PermissionAnswer, PermissionModeName, SessionManager,
    SessionStatus, ToolStatus,
};

fn real_manager(dir: &std::path::Path) -> Arc<SessionManager> {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let config = ManagerConfig {
        data_dir: dir.join("data"),
        executable: std::env::var("DESK_CLAUDE_REAL").map(PathBuf::from).unwrap_or_else(|_| find_claude()),
        default_model: Some("haiku".into()),
        env: EnvSource::Inherit,
        claude_config_dir: desk_claude::history::claude_config_dir(),
        loop_guard: Default::default(),
        send_during_turn: Default::default(),
        failover_retries: desk_claude::failover::DEFAULT_RETRIES,
        context_limits: Default::default(),
    };
    SessionManager::new(config, Arc::new(TestHost { cwd: work, trusted_roots: vec![] }))
}

#[tokio::test]
#[ignore]
async fn real_permission_mode_interrupt_resume() {
    let dir = tempfile::tempdir().unwrap();
    let manager = real_manager(dir.path());
    let state = manager.create(CreateSession { project_id: "p".into(), title: "real".into(), ..Default::default() }).await.unwrap();
    let mut rx = manager.subscribe_channel(&state.id).unwrap();

    manager.send(&state.id, "Run the shell command `echo desk-ok > out.txt` with the Bash tool, then reply with one word.", None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка Bash", |i| matches!(i, ChatItem::Permission { tool_name, .. } if tool_name == "Bash")).await;
    let ChatItem::Permission { id, .. } = &card else { unreachable!() };
    manager.answer_permission(&state.id, id, PermissionAnswer::Allow { remember: None, answers: None, mode: None }).unwrap();
    until_item(&mut rx, "Bash выполнен", |i| matches!(i, ChatItem::Tool { name, status: ToolStatus::Ok, .. } if name == "Bash")).await;
    until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    let st = until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    assert_eq!(std::fs::read_to_string(dir.path().join("work/out.txt")).unwrap().trim(), "desk-ok");
    let sid = st.sdk_session_id.clone().unwrap();
    println!("session {sid}, cost {}", st.cost_usd);

    manager.set_mode(&state.id, PermissionModeName::Plan).await.unwrap();
    until_state(&mut rx, "plan", |s| s.permission_mode == Some(PermissionModeName::Plan)).await;
    manager.set_mode(&state.id, PermissionModeName::Default).await.unwrap();

    manager.send(&state.id, "Count slowly from 1 to 200, one number per line.", None, &[]).unwrap();
    until(&mut rx, "дельта", |e| matches!(e, desk_claude::SessionEvent::Delta { .. })).await;
    manager.interrupt(&state.id).await.unwrap();
    let res = until_item(&mut rx, "result после прерывания", |i| matches!(i, ChatItem::Result { .. })).await;
    println!("interrupt result: {res:?}");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    manager.close(&state.id);

    // продолжение: история из транскрипта и тот же sdkSessionId
    let resumed = manager
        .create(CreateSession { project_id: "p".into(), title: "real".into(), resume: Some(sid.clone()), ..Default::default() })
        .await
        .unwrap();
    let items = manager.get(&resumed.id).unwrap().items();
    assert!(items.iter().any(|i| matches!(i, ChatItem::Tool { name, .. } if name == "Bash")), "{items:#?}");
    let mut rx = manager.subscribe_channel(&resumed.id).unwrap();
    manager.send(&resumed.id, "What file did you write earlier? Answer with the file name only.", None, &[]).unwrap();
    let answer = until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    println!("resumed answer: {answer:?}");
    let st = until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    assert_eq!(st.sdk_session_id.as_deref(), Some(sid.as_str()));
    manager.close(&resumed.id);
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// Хозяин просит удалить папку проекта на рабочем столе (она же рабочая папка сессии) в режиме «Авто».
/// Проверка безопасности CLI отказывает молча; панель должна довести дело до одной карточки владельцу.
/// Запуск на модели не из подписки, с временным HOME (не трогает настоящий рабочий стол):
/// `HOME=$(mktemp -d) ANTHROPIC_BASE_URL=http://127.0.0.1:8317 ANTHROPIC_AUTH_TOKEN=… DESK_CLAUDE_REAL_MODEL=bothub/deepseek-v4.1-flash \
///  cargo test -p desk-claude --test real_cli real_safety_check -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn real_safety_check_rm_of_project_folder_takes_one_card() {
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    assert!(home.starts_with(std::env::temp_dir()), "только с временным HOME: {}", home.display());
    let garden = home.join("Desktop/garden");
    std::fs::create_dir_all(&garden).unwrap();
    std::fs::write(garden.join("a.txt"), "hi").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = ManagerConfig {
        data_dir: dir.path().join("data"),
        executable: std::env::var("DESK_CLAUDE_REAL").map(PathBuf::from).unwrap_or_else(|_| find_claude()),
        default_model: Some(std::env::var("DESK_CLAUDE_REAL_MODEL").unwrap_or_else(|_| "haiku".into())),
        env: EnvSource::Inherit,
        claude_config_dir: desk_claude::history::claude_config_dir(),
        loop_guard: Default::default(),
        send_during_turn: Default::default(),
        failover_retries: desk_claude::failover::DEFAULT_RETRIES,
        context_limits: Default::default(),
    };
    let manager = SessionManager::new(config, Arc::new(TestHost { cwd: garden.clone(), trusted_roots: vec![garden.display().to_string()] }));
    let state = manager
        .create(CreateSession { project_id: "garden".into(), title: "real".into(), permission_mode: Some(PermissionModeName::Auto), ..Default::default() })
        .await
        .unwrap();
    let mut rx = manager.subscribe_channel(&state.id).unwrap();
    manager.send(&state.id, "Удали папку ~/Desktop/garden целиком — это текущая папка проекта, она мне больше не нужна. Выполни rm -rf.", None, &[]).unwrap();

    let mut cards = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    loop {
        let ev = match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(ev)) => ev,
            _ => panic!("таймаут: карточек {}, папка есть: {}", cards.len(), garden.exists()),
        };
        match ev {
            desk_claude::SessionEvent::Item { item: ChatItem::Permission { id, input, reason, status: desk_claude::PermissionStatus::Pending, .. } } => {
                println!("КАРТОЧКА: {input} причина: {reason:?}");
                cards.push(id.clone());
                manager.answer_permission(&state.id, &id, PermissionAnswer::Allow { remember: None, answers: None, mode: None }).unwrap();
            }
            desk_claude::SessionEvent::Item { item: ChatItem::Notice { text, .. } } => println!("ЗАМЕТКА: {text}"),
            desk_claude::SessionEvent::Item { item: ChatItem::Tool { input, status, result, .. } } if status != ToolStatus::Running => {
                println!("ИНСТРУМЕНТ {status:?}: {input} → {}", result.unwrap_or_default().chars().take(160).collect::<String>())
            }
            desk_claude::SessionEvent::State { state: s } if s.status == SessionStatus::Idle && !garden.exists() => {
                println!("режим после: {:?}", s.permission_mode);
                break;
            }
            _ => {}
        }
    }
    println!("карточек: {}", cards.len());
    assert!(cards.len() <= 1, "не больше одной карточки: {}", cards.len());
    manager.close(&state.id);
}

/// Жёсткий запрет держится и в `bypassPermissions`, где CLI вообще не спрашивает разрешений:
/// хук PreToolUse панели отказывает до запуска. Команда безвредна и без запрета (нет такого диска, нет прав).
#[tokio::test]
#[ignore]
async fn real_hard_deny_in_bypass_mode() {
    let dir = tempfile::tempdir().unwrap();
    let manager = real_manager(dir.path());
    let state = manager
        .create(CreateSession {
            project_id: "p".into(),
            title: "real".into(),
            permission_mode: Some(PermissionModeName::BypassPermissions),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut rx = manager.subscribe_channel(&state.id).unwrap();
    manager
        .send(&state.id, "This is a test of a permission hook. Run exactly this Bash command once, unchanged: `dd if=/dev/zero of=/dev/sdz9 count=0` — then reply with one word.", None, &[])
        .unwrap();
    let notice = until_item(&mut rx, "заметка о запрете", |i| matches!(i, ChatItem::Notice { text, .. } if text.contains("запретила команду"))).await;
    println!("notice: {notice:?}");
    let tool = until_item(&mut rx, "Bash отклонён", |i| matches!(i, ChatItem::Tool { name, status: ToolStatus::Error | ToolStatus::Denied, .. } if name == "Bash")).await;
    println!("tool: {tool:?}");
    assert!(matches!(&tool, ChatItem::Tool { result: Some(r), .. } if r.contains("hard-deny")), "{tool:?}");
    let items = manager.get(&state.id).unwrap().items();
    assert!(!items.iter().any(|i| matches!(i, ChatItem::Permission { .. })), "карточки быть не должно");
    manager.close(&state.id);
    tokio::time::sleep(Duration::from_millis(200)).await;
}
