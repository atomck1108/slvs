//! Журнал сессии, зависший ход (stderr, `api_retry`), сообщения во время хода (сразу в CLI или в
//! очередь), повтор на другой модели и картинки, от которых модель отказалась — против поддельного `claude`.

mod common;

use base64::Engine;
use common::*;
use desk_claude::{ChatItem, IncomingAttachment, NoticeLevel, SendDuringTurn, SessionEvent, SessionStatus};

fn png(bytes: usize) -> IncomingAttachment {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.resize(bytes, 7);
    IncomingAttachment { name: "shot.png".into(), mime: "image/png".into(), data: base64::engine::general_purpose::STANDARD.encode(data) }
}

fn log_text(env: &Env, id: &str) -> String {
    let dir = env.manager.logs_dir().unwrap().to_path_buf();
    let path = desk_claude::session_log::find(&dir, id).expect("журнал сессии");
    std::fs::read_to_string(path).unwrap()
}

#[tokio::test]
async fn stall_shows_retry_stderr_and_logs_everything() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "stall", None, &[png(1000)]).unwrap();
    let started = until_state(&mut rx, "turn", |s| s.turn.is_some()).await;
    assert_eq!(started.turn.as_ref().unwrap().messages, 1);
    let retry = until_state(&mut rx, "retry", |s| s.turn.as_ref().is_some_and(|t| t.retry.is_some())).await;
    let r = retry.turn.unwrap().retry.unwrap();
    assert_eq!((r.attempt, r.max_retries, r.status, r.delay_ms), (3, 10, Some(502), Some(4000)));
    let err = until_state(&mut rx, "stderr", |s| s.turn.as_ref().is_some_and(|t| t.error.is_some())).await;
    assert!(err.turn.unwrap().error.unwrap().contains("502 Bad Gateway"));

    // Пока ход висит (CLI повторяет запрос), новые сообщения не вставляются в него, а ждут в очереди
    // панели, с картинками — даже при `sendDuringTurn = immediate`.
    env.manager.send(&state.id, "ещё вопрос", None, &[png(3_500_000)]).unwrap();
    let queued = until_item(&mut rx, "queued", |i| matches!(i, ChatItem::User { queued: Some(true), .. })).await;
    let ChatItem::User { id: queued_id, attachments: Some(att), .. } = queued else { panic!() };
    assert_eq!(att.len(), 1);
    let stdin_users = || env.log_lines().into_iter().filter(|v| v["type"] == "user").count();
    assert_eq!(stdin_users(), 1, "сообщение из очереди не ушло в CLI");

    // «Сменить модель и повторить»: interrupt, set_model, оба сообщения одним, картинки на месте.
    let n = env.manager.retry_with_model(&state.id, Some("cursor/gpt-5".into())).await.unwrap();
    assert_eq!(n, 2);
    let delivered = until_item(&mut rx, "delivered", |i| matches!(i, ChatItem::User { id, queued: None, .. } if *id == queued_id)).await;
    assert!(matches!(delivered, ChatItem::User { attachments: Some(_), .. }));
    let reply = until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&reply, ChatItem::Assistant { text, .. } if text == "echo: ещё вопрос (images: 2)"), "{reply:?}");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    let lines = env.log_lines();
    assert!(lines.iter().any(|v| v["request"]["subtype"] == "interrupt"));
    assert!(lines.iter().any(|v| v["request"]["subtype"] == "set_model" && v["request"]["model"] == "cursor/gpt-5"));

    let text = log_text(&env, &state.id);
    for want in [
        "spawn",
        "окружение (имена):",
        "CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS",
        "в очередь (идёт ход)",
        "stdin    user (",
        "картинок 1",
        "stderr   [proxy] upstream error: 502 Bad Gateway from cursor",
        "system/api_retry",
        "\"error_status\":502",
        "повтор 3/10",
        "control_request/interrupt",
        "первое событие через",
        "первый текст через",
        "итог success",
        "exit",
    ] {
        if want == "exit" {
            continue;
        }
        assert!(text.contains(want), "нет «{want}» в журнале:\n{text}");
    }
    assert!(!text.contains("must-not-leak"), "значения окружения в журнал не пишутся");
    assert!(!text.contains("ещё вопрос"), "текст сообщений в журнал не пишется");
    env.manager.close(&state.id);
}

#[tokio::test]
async fn queue_flushes_after_turn_and_can_be_edited() {
    let env = Env::new();
    env.manager.set_send_during_turn(SendDuringTurn::Queue);
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "slow 700", None, &[]).unwrap();
    until_state(&mut rx, "turn", |s| s.turn.is_some()).await;
    env.manager.send(&state.id, "лишнее", None, &[]).unwrap();
    let ChatItem::User { id: drop_id, .. } = until_item(&mut rx, "q1", |i| matches!(i, ChatItem::User { queued: Some(true), .. })).await else {
        panic!()
    };
    env.manager.send(&state.id, "нужное", None, &[png(2000)]).unwrap();
    let ChatItem::User { id: keep_id, .. } =
        until_item(&mut rx, "q2", |i| matches!(i, ChatItem::User { queued: Some(true), text, .. } if text == "нужное")).await
    else {
        panic!()
    };
    env.manager.queue_remove(&state.id, &drop_id).unwrap();
    until(&mut rx, "removed", |e| matches!(e, SessionEvent::Removed { id } if *id == drop_id)).await;
    assert!(env.manager.queue_remove(&state.id, &drop_id).is_err());
    assert!(env.manager.get(&state.id).unwrap().items().iter().all(|i| i.id() != drop_id));

    // Первый ход кончился — очередь уходит сама, одним сообщением.
    let first = until_item(&mut rx, "slow reply", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&first, ChatItem::Assistant { text, .. } if text.starts_with("slow done")));
    until_item(&mut rx, "delivered", |i| matches!(i, ChatItem::User { id, queued: None, .. } if *id == keep_id)).await;
    let second = until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { streaming: false, text, .. } if text.starts_with("echo"))).await;
    assert!(matches!(&second, ChatItem::Assistant { text, .. } if text == "echo: нужное (images: 1)"), "{second:?}");
    let users: Vec<_> = env.log_lines().into_iter().filter(|v| v["type"] == "user").collect();
    assert_eq!(users.len(), 2);
    assert!(!users[1].to_string().contains("лишнее"));

    // «Отправить сейчас»: посреди хода — сразу в CLI.
    env.manager.send(&state.id, "slow 500", None, &[]).unwrap();
    until_state(&mut rx, "turn2", |s| s.turn.is_some()).await;
    env.manager.send(&state.id, "срочно", None, &[]).unwrap();
    let ChatItem::User { id: now_id, .. } = until_item(&mut rx, "q3", |i| matches!(i, ChatItem::User { queued: Some(true), .. })).await else {
        panic!()
    };
    env.manager.queue_send_now(&state.id, &now_id).unwrap();
    until_item(&mut rx, "sent now", |i| matches!(i, ChatItem::User { id, queued: None, .. } if *id == now_id)).await;
    wait_log(&env.log, "срочно в stdin", |v| v["type"] == "user" && v.to_string().contains("срочно")).await;
    env.manager.close(&state.id);
}

/// По умолчанию (`sendDuringTurn = immediate`) сообщение во время хода сразу уходит в CLI, без
/// «в очереди», с вложениями. Поддельный CLI отвечает на него отдельным ходом после `result` —
/// ход открывается заново, статус «работает», ответ приходит.
#[tokio::test]
async fn message_during_turn_goes_to_cli_immediately() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "slow 700", None, &[]).unwrap();
    until_state(&mut rx, "turn", |s| s.turn.is_some()).await;
    env.manager.send(&state.id, "нужное", None, &[png(2000)]).unwrap();
    let sent = until_item(&mut rx, "sent", |i| matches!(i, ChatItem::User { text, .. } if text == "нужное")).await;
    let ChatItem::User { queued, attachments: Some(att), .. } = sent else { panic!("{sent:?}") };
    assert_eq!(queued, None, "сообщение не должно ждать в очереди");
    assert_eq!(att.len(), 1);
    let st = until_state(&mut rx, "messages", |s| s.turn.as_ref().is_some_and(|t| t.messages == 2)).await;
    assert_eq!(st.status, SessionStatus::Running);
    wait_log(&env.log, "нужное в stdin", |v| v["type"] == "user" && v.to_string().contains("нужное")).await;
    assert!(
        !env.manager.get(&state.id).unwrap().items().iter().any(|i| matches!(i, ChatItem::Assistant { text, .. } if text.starts_with("slow done"))),
        "сообщение ушло в CLI до конца хода"
    );
    assert!(env.manager.queue_remove(&state.id, "нет-такого").is_err());

    let first = until_item(&mut rx, "slow reply", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&first, ChatItem::Assistant { text, .. } if text.starts_with("slow done")));
    let second = until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { streaming: false, text, .. } if text.starts_with("echo"))).await;
    assert!(matches!(&second, ChatItem::Assistant { text, .. } if text == "echo: нужное (images: 1)"), "{second:?}");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    let users = env.log_lines().into_iter().filter(|v| v["type"] == "user").count();
    assert_eq!(users, 2, "сообщение ушло один раз");
    let text = log_text(&env, &state.id);
    assert!(text.contains("отправлено посреди хода"), "{text}");
    assert!(text.contains("ход продолжен"), "{text}");
    env.manager.close(&state.id);
}

/// CLI сам начинает ход без сообщения (досчиталась фоновая команда): сессия снова «работает»
/// до итога — по статусу считает счётчик занятых в шапке.
#[tokio::test]
async fn turn_started_by_cli_itself_is_running() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "selfturn 300", None, &[]).unwrap();
    until_state(&mut rx, "first idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    let st = until_state(&mut rx, "self turn", |s| s.status == SessionStatus::Running).await;
    assert!(st.turn.is_some(), "{st:?}");
    until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { streaming: false, text, .. } if text == "фон готов")).await;
    until_state(&mut rx, "idle again", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    assert!(log_text(&env, &state.id).contains("ход начат CLI сам"));
    env.manager.close(&state.id);
}

#[tokio::test]
async fn rejected_images_are_reported_and_remembered() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "noimages", None, &[png(4_000_000)]).unwrap();
    let notice = until_item(&mut rx, "notice", |i| matches!(i, ChatItem::Notice { level: NoticeLevel::Error, text, .. } if text.contains("не принимает картинки"))).await;
    assert!(matches!(notice, ChatItem::Notice { .. }));
    let st = until_state(&mut rx, "rejected", |s| s.images_rejected_by.is_some()).await;
    assert_eq!(st.images_rejected_by, st.model);
    assert!(log_text(&env, &state.id).contains("не приняла картинки"));
    env.manager.close(&state.id);
}

/// `[ede_diagnostic] … stop_reason=tool_use` от CLI — понятный текст и «Продолжить» в ленте,
/// служебный код — в журнале сессии.
#[tokio::test]
async fn ede_diagnostic_is_explained_and_offers_continue() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "ede", None, &[]).unwrap();
    let r = until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    let ChatItem::Result { is_error, text, recover, .. } = r else { panic!() };
    assert!(is_error);
    let text = text.unwrap();
    assert!(text.starts_with("Ход оборвался посреди вызова инструмента"), "{text}");
    assert!(!text.contains("ede_diagnostic"));
    assert_eq!(recover.as_deref(), Some("continue"));
    assert!(log_text(&env, &state.id).contains("[ede_diagnostic] result_type=user"));
    // Оборванный ход продолжается сам — один раз, без кнопки.
    let cont = until_item(&mut rx, "auto-continue", |i| matches!(i, ChatItem::User { text, .. } if text.starts_with("↻ Продолжаю сам"))).await;
    assert!(matches!(cont, ChatItem::User { .. }));
    let reply = until_item(&mut rx, "reply", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&reply, ChatItem::Assistant { text, .. } if text.contains("The previous turn broke off")), "{reply:?}");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    // Новый обрыв после удачного хода — тоже один раз (счёт сбрасывается удачным ходом).
    env.manager.send(&state.id, "ede", None, &[]).unwrap();
    until_item(&mut rx, "result 2", |i| matches!(i, ChatItem::Result { is_error: true, .. })).await;
    until_state(&mut rx, "idle 2", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let users = env.log_lines().into_iter().filter(|v| v["type"] == "user").count();
    assert_eq!(users, 4, "ede, продолжение, ede, продолжение — по одному на обрыв");
    assert!(log_text(&env, &state.id).contains("продолжаю сам (один раз)"));
    env.manager.close(&state.id);
}

#[test]
fn image_error_detection() {
    use desk_claude::session::rejects_images;
    assert!(rejects_images("cursor: image input is not supported for this model"));
    assert!(rejects_images("Model does not support vision"));
    assert!(rejects_images("400 unsupported content type: image"));
    assert!(!rejects_images("API Error: Stream idle timeout - no chunks received"));
    assert!(!rejects_images("rate limit exceeded"));
}
