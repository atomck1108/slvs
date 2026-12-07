//! Запрос слишком большой для провайдера и модель, которую CLI получает на самом деле, против
//! поддельного `claude`: ошибка плагина Cursor «executor envelope exceeds 4 MiB» — повод
//! `context_too_large` с понятной подписью; проверка перед `--resume`; алиас со слотом.

mod common;

use common::*;
use desk_claude::{ChatItem, CreateSession, ManagerEvent, NoticeLevel, SessionStatus};

#[tokio::test]
async fn envelope_error_is_context_too_large_with_label() {
    let env = Env::new();
    let state = env
        .manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Тест".into(), model: Some("cursor/claude-4.5-sonnet".into()), ..Default::default() })
        .await
        .unwrap();
    let mut events = env.manager.events();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "envelope", None, &[]).unwrap();
    let t = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Ok(ManagerEvent::Failover { trigger, .. }) = events.recv().await {
                return trigger;
            }
        }
    })
    .await
    .expect("повод");
    assert_eq!((t.kind.as_str(), t.provider.as_str()), (desk_claude::failover::CONTEXT_TOO_LARGE, "cursor"));
    assert_eq!(t.reason, "запрос слишком большой для Cursor");
    let notice = until_item(&mut rx, "полоса ошибки", |i| matches!(i, ChatItem::Notice { level: NoticeLevel::Error, .. })).await;
    let ChatItem::Notice { text, .. } = notice else { unreachable!() };
    assert!(text.starts_with("Запрос слишком большой для Cursor"), "{text}");
    assert!(!text.contains("unknown"), "{text}");
    let result = until_item(&mut rx, "итог", |i| matches!(i, ChatItem::Result { .. })).await;
    let ChatItem::Result { is_error, text, .. } = result else { unreachable!() };
    assert!(is_error);
    assert_eq!(text.as_deref(), Some("Запрос слишком большой для Cursor"), "итог «ошибка» не пустой");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle && s.turn.is_none()).await;
    // Ход сорван — его сообщение можно отправить один раз в новом разговоре.
    let taken = env.manager.take_unanswered(&state.id).await.unwrap().expect("неотвеченное");
    assert_eq!(taken.prompt, "envelope");
}

/// Транскрипт `uuid` в папке Claude Code теста: `bytes` байт картинкой base64.
fn big_transcript(env: &Env, uuid: &str, bytes: usize) {
    let dir = env.dir.path().join("claude").join("projects").join("-work");
    std::fs::create_dir_all(&dir).unwrap();
    let img = "A".repeat(bytes);
    let lines = [
        format!(r#"{{"type":"user","uuid":"u1","sessionId":"{uuid}","message":{{"role":"user","content":[{{"type":"text","text":"посмотри скрин"}},{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{img}"}}}}]}}}}"#),
        format!(r#"{{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"{uuid}","message":{{"id":"m1","role":"assistant","model":"opus","content":[{{"type":"text","text":"Вижу ошибку на скрине."}}]}}}}"#),
    ];
    std::fs::write(dir.join(format!("{uuid}.jsonl")), lines.join("\n") + "\n").unwrap();
}

#[tokio::test]
async fn preflight_starts_fresh_for_big_transcript_on_cursor() {
    let env = Env::new();
    let uuid = "11111111-2222-4333-8444-555555555555";
    big_transcript(&env, uuid, 3_500_000);
    let state = env
        .manager
        .create(CreateSession {
            project_id: "gearsmiths".into(),
            title: "Тест".into(),
            resume: Some(uuid.into()),
            model: Some("cursor/claude-4.5-sonnet".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(state.rolled_from.as_deref(), Some(uuid));
    assert_eq!(state.sdk_session_id, None, "не --resume");
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "заполни план и продолжи работу", None, &[]).unwrap();
    until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    let lines = env.log_lines();
    let argv: Vec<String> = serde_json::from_value(lines[0]["argv"].clone()).unwrap();
    assert!(!argv.iter().any(|a| a.starts_with("--resume")), "{argv:?}");
    let user = lines.iter().find(|v| v["type"] == "user").expect("сообщение");
    let prompt = user["message"]["content"].as_str().expect("без картинок — строкой");
    assert!(prompt.starts_with(desk_claude::injected::HANDOFF_OPEN), "{prompt}");
    assert!(prompt.contains(uuid) && prompt.contains("посмотри скрин") && prompt.ends_with("заполни план и продолжи работу"), "{prompt}");
    assert!(prompt.len() < 10_000, "картинки base64 не переносятся");
    // Лента показывает прежнее и само сообщение без блока передачи дел.
    let items = env.manager.get(&state.id).unwrap().items();
    assert!(items.iter().any(|i| matches!(i, ChatItem::User { text, .. } if text == "заполни план и продолжи работу")));

    // Тот же разговор на Claude (предела запроса нет, по токенам без картинок влезает) — `--resume`.
    let env = Env::new();
    big_transcript(&env, uuid, 3_500_000);
    let state = env
        .manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Тест".into(), resume: Some(uuid.into()), model: Some("opus".into()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(state.rolled_from, None);
    assert_eq!(state.sdk_session_id.as_deref(), Some(uuid));
}

#[tokio::test]
async fn alias_never_remapped_by_slots() {
    // Процесс на cursor/… выставил слоты: `set_model opus` ушёл бы в Cursor — отказ «нужен перезапуск».
    let env = Env::new();
    let state = env
        .manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Тест".into(), model: Some("cursor/gpt-5".into()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(state.launch_model.as_deref(), Some("cursor/gpt-5"));
    let err = env.manager.set_model(&state.id, Some("opus".into())).await.unwrap_err();
    assert!(err.to_string().starts_with(desk_claude::session::NEEDS_RESTART), "{err}");
    // Полный id Claude — не алиас: слот его не перебивает.
    env.manager.set_model(&state.id, Some("claude-opus-5-5".into())).await.unwrap();

    // Слот владельца мимо подписки не перебивает выбранный алиас: CLI получает именно его.
    let env = Env::with(vec![("ANTHROPIC_DEFAULT_OPUS_MODEL".into(), "cursor/claude-4.5-sonnet".into())]);
    let state = env
        .manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Тест".into(), model: Some("opus".into()), ..Default::default() })
        .await
        .unwrap();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "model?", None, &[]).unwrap();
    let reply = until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    let ChatItem::Assistant { text, .. } = reply else { unreachable!() };
    assert_eq!(text, "model: opus");
    let lines = env.log_lines();
    assert_eq!(lines[0]["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], serde_json::Value::Null);
    // Журнал сессии: выбранная модель, --model, переменные модели, init и ответ.
    let log_dir = env.data().join("logs").join("sessions");
    let journal: String = std::fs::read_dir(&log_dir).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect();
    assert!(journal.contains("убран ANTHROPIC_DEFAULT_OPUS_MODEL=cursor/claude-4.5-sonnet"), "{journal}");
    assert!(journal.contains("init: CLI работает на opus"), "{journal}");
}
