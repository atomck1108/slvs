//! Защита от петли против поддельного `claude` (`loop <n>`): модель n раз пишет тот же текст и
//! запускает тот же Bash с пустым результатом, как модель, которая не видит результатов.

mod common;

use common::*;
use desk_claude::loop_guard::LoopKind;
use desk_claude::{ChatItem, CreateSession, NoticeLevel, ToolStatus};

fn log_text(env: &Env, id: &str) -> String {
    let dir = env.manager.logs_dir().unwrap().to_path_buf();
    let path = desk_claude::session_log::find(&dir, id).expect("журнал сессии");
    std::fs::read_to_string(path).unwrap()
}

async fn cursor_session(env: &Env) -> desk_claude::SessionState {
    env.manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Куратор".into(), model: Some("cursor/fake".into()), ..Default::default() })
        .await
        .unwrap()
}

#[tokio::test]
async fn loop_is_interrupted_at_five_and_can_be_retried() {
    let env = Env::new();
    let state = cursor_session(&env).await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "loop 12", None, &[]).unwrap();

    until_item(&mut rx, "notice", |i| matches!(i, ChatItem::Notice { level: NoticeLevel::Error, text, .. } if text.contains("повторяет одно и то же (3 раз)"))).await;
    let alert = until_state(&mut rx, "полоса", |s| s.loop_alert.is_some()).await.loop_alert.unwrap();
    assert_eq!(alert.count, 3);
    assert_eq!(alert.auto_interrupt_at, 5);
    assert!(!alert.interrupted);
    let alert = until_state(&mut rx, "прерван", |s| s.loop_alert.as_ref().is_some_and(|a| a.interrupted)).await.loop_alert.unwrap();
    assert!(alert.count >= 5, "{alert:?}");
    // Ход закрылся прерыванием, а полоса осталась до следующего хода.
    let ended = until_state(&mut rx, "итог", |s| s.turn.is_none()).await;
    assert!(ended.loop_alert.is_some());

    let log = log_text(&env, &state.id);
    assert!(log.contains("пустой результат"), "{log}");
    assert!(log.contains("модель повторяет"), "{log}");
    assert!(log.contains("других живых сессий на этом разговоре нет"), "{log}");
    assert!(log.contains("ход прерван"), "{log}");
    assert!(!log.contains("send_to_task заблокирован"), "до записи на доску ход не дошёл");

    // «Сменить модель и повторить»: сообщение прерванного хода уходит снова, полоса снимается.
    let sent = env.manager.retry_with_model(&state.id, Some("cursor/gpt-5".into())).await.unwrap();
    assert_eq!(sent, 1);
    let st = until_state(&mut rx, "новый ход", |s| s.turn.is_some()).await;
    assert!(st.loop_alert.is_none());
    env.manager.close(&state.id);
}

#[tokio::test]
async fn board_writes_are_blocked_after_loop() {
    let env = Env::new();
    let state = cursor_session(&env).await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    // Четыре повтора: полоса есть, до автопрерывания (5) не дошло — модель пытается написать агенту.
    env.manager.send(&state.id, "loop 4", None, &[]).unwrap();
    let item = until_item(&mut rx, "send_to_task", |i| {
        matches!(i, ChatItem::Tool { name, result: Some(_), .. } if name == "mcp__slvs__send_to_task")
    })
    .await;
    let ChatItem::Tool { status, result: Some(result), .. } = item else { panic!() };
    assert_eq!(status, ToolStatus::Error);
    assert!(result.contains("loop guard"), "{result}");
    let st = until_state(&mut rx, "итог", |s| s.turn.is_none()).await;
    let alert = st.loop_alert.unwrap();
    assert_eq!(alert.count, 4);
    assert!(!alert.interrupted);
    assert!(matches!(alert.kind, LoopKind::Tool | LoopKind::Text | LoopKind::Empty));
    assert!(log_text(&env, &state.id).contains("mcp__slvs__send_to_task заблокирован"));

    // Следующий ход начинается с чистого листа: полосы нет, доска снова доступна.
    env.manager.send(&state.id, "привет", None, &[]).unwrap();
    let st = until_state(&mut rx, "новый ход", |s| s.turn.is_some()).await;
    assert!(st.loop_alert.is_none());
    env.manager.close(&state.id);
}
