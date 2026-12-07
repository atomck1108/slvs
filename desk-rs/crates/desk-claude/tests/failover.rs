//! Поводы сменить модель (`desk_claude::failover`) против поддельного `claude`: сессия сообщает
//! панели повод один раз, сообщения хода ждут повтора, перезапуск забирает неотвеченное.

mod common;

use common::*;
use desk_claude::{ChatItem, ManagerEvent, SessionStatus};
use tokio::sync::broadcast;

async fn next_failover(rx: &mut broadcast::Receiver<ManagerEvent>) -> desk_claude::failover::FailoverTrigger {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Ok(ManagerEvent::Failover { trigger, .. }) = rx.recv().await {
                return trigger;
            }
        }
    })
    .await
    .expect("повод сменить модель")
}

#[tokio::test]
async fn model_unavailable_then_retry_resends_once() {
    let env = Env::new();
    let state = env.create().await;
    let mut events = env.manager.events();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "nomodel", None, &[]).unwrap();
    let t = next_failover(&mut events).await;
    assert_eq!(t.kind, "model_unavailable");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    // Повтор на другой модели: сорванное сообщение уходит один раз.
    let n = env.manager.retry_with_model(&state.id, Some("cursor/gpt-5".into())).await.unwrap();
    assert_eq!(n, 1);
    until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { text, streaming: false, .. } if text.starts_with("echo: nomodel"))).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    let users = env.log_lines().into_iter().filter(|v| v["type"] == "user").count();
    assert_eq!(users, 2, "исходное сообщение и один повтор");
    // Повторять больше нечего.
    assert!(env.manager.retry_with_model(&state.id, Some("opus".into())).await.is_err());
}

#[tokio::test]
async fn rate_limit_and_server_errors_are_triggers() {
    let env = Env::new();
    let state = env.create().await;
    let mut events = env.manager.events();
    env.manager.send(&state.id, "ratelimit", None, &[]).unwrap();
    let t = next_failover(&mut events).await;
    assert_eq!(t.kind, "rate_limit");
    assert!(t.until.is_some());

    // 502 на третьем повторе — повод; ход сессия сама не прерывает.
    let env = Env::new();
    let state = env.create().await;
    let mut events = env.manager.events();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "stall", None, &[]).unwrap();
    let t = next_failover(&mut events).await;
    assert_eq!(t.kind, "server_errors");
    until_state(&mut rx, "retry", |s| s.turn.as_ref().is_some_and(|t| t.retry.is_some())).await;
    assert!(!env.log_lines().iter().any(|v| v["request"]["subtype"] == "interrupt"));
    // Перезапуск на другой модели: ход прерван, неотвеченное — одним сообщением.
    let taken = env.manager.take_unanswered(&state.id).await.unwrap().expect("неотвеченное");
    assert_eq!((taken.prompt.as_str(), taken.display_text.as_str()), ("stall", "stall"));
    assert!(env.log_lines().iter().any(|v| v["request"]["subtype"] == "interrupt"));
}

#[tokio::test]
async fn ordinary_turns_raise_nothing() {
    let env = Env::new();
    let state = env.create().await;
    let mut events = env.manager.events();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "привет", None, &[]).unwrap();
    until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    // Прерывание владельцем — тоже не повод.
    env.manager.send(&state.id, "hang", None, &[]).unwrap();
    // Interrupt — когда поддельный CLI уже начал ход (иначе он сбросит отметку прерывания).
    until_item(&mut rx, "working", |i| matches!(i, ChatItem::Assistant { streaming: true, .. })).await;
    env.manager.interrupt(&state.id).await.unwrap();
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    while let Ok(e) = events.try_recv() {
        assert!(!matches!(e, ManagerEvent::Failover { .. }), "{e:?}");
    }
}
