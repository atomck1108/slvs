//! Сессии против поддельного `claude` (`src/bin/fake_claude.rs`), говорящего протоколом stream-json.

mod common;

use std::time::Duration;

use base64::Engine;
use common::*;
use desk_claude::{
    ChatItem, CreateSession, IncomingAttachment, ManagerEvent, NoticeLevel, PermissionAnswer, PermissionModeName,
    PermissionStatus, SessionEvent, SessionState, SessionStatus, ToolStatus,
};
use serde_json::{json, Value};

fn permission_id(item: &ChatItem) -> String {
    match item {
        ChatItem::Permission { id, .. } => id.clone(),
        _ => panic!("не карточка: {item:?}"),
    }
}

#[tokio::test]
async fn echo_turn_streams_and_remembers_session() {
    let env = Env::new();
    let mut bus = env.manager.events();
    let state = env.create().await;
    assert_eq!(state.status, SessionStatus::Idle);
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    assert!(matches!(rx.recv().await, Some(SessionEvent::Snapshot { .. })));

    env.manager.send(&state.id, "  привет  ", None, &[]).unwrap();
    let user = until_item(&mut rx, "user", |i| matches!(i, ChatItem::User { .. })).await;
    assert!(matches!(&user, ChatItem::User { text, with_context: false, attachments: None, .. } if text == "привет"));
    until_state(&mut rx, "running", |s| s.status == SessionStatus::Running).await;
    let init = until_state(&mut rx, "init", |s| s.sdk_session_id.is_some()).await;
    assert_eq!(init.model.as_deref(), Some("fake-model"));
    assert_eq!(init.permission_mode, Some(PermissionModeName::Default));
    assert_eq!(init.mcp[0].name, "agtx");

    let item = until_item(&mut rx, "assistant final", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    match &item {
        ChatItem::Assistant { id, text, parent_id: None, .. } => {
            assert_eq!(text, "echo: привет (images: 0)");
            assert!(id.starts_with("s:msg-"), "id блока — из стрима: {id}");
        }
        other => panic!("{other:?}"),
    }
    let result = until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    assert!(matches!(result, ChatItem::Result { is_error: false, turns: 1, duration_ms: 12, text: None, .. }));
    let idle = until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    assert!((idle.cost_usd - 0.01).abs() < 1e-9);

    // sessions.json — как у TS: запись с проектом и рабочей папкой.
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(env.data().join("sessions.json")).unwrap()).unwrap();
    assert_eq!(raw[0]["sdkSessionId"], json!(idle.sdk_session_id));
    assert_eq!(raw[0]["projectId"], "gearsmiths");
    assert_eq!(raw[0]["taskKey"], Value::Null);
    assert_eq!(raw[0]["cwd"], json!(idle.cwd));
    assert!(raw[0].get("coordinator").is_none());
    let ctx = env.manager.sessions_for_context("gearsmiths", None);
    assert_eq!(ctx.active.len(), 1);
    assert!(ctx.stored.is_empty(), "открытая сессия не дублируется в stored");

    let mut seen = Vec::new();
    while let Ok(ev) = bus.try_recv() {
        seen.push(ev);
    }
    assert!(seen.contains(&ManagerEvent::SessionsChanged));
    assert!(seen.contains(&ManagerEvent::TasksChanged { project: "gearsmiths".into() }));
    // Токены хода: итог result (выход 9 — окончательный, у блока assistant было 7).
    let usage = seen
        .iter()
        .find_map(|e| match e {
            ManagerEvent::TurnUsage(u) => Some(u.clone()),
            _ => None,
        })
        .expect("нет TurnUsage");
    assert_eq!(usage.session_id, idle.id);
    assert_eq!(usage.project_id, "gearsmiths");
    assert_eq!(usage.model.as_deref(), Some("fake-model"));
    assert_eq!(usage.result_id, result.id());
    assert_eq!(
        usage.usage,
        desk_claude::usage::TokenUsage { input_tokens: 100, output_tokens: 9, cache_read_tokens: 50, cache_creation_tokens: 3 }
    );

    // Как SDK: аргументы, initialize с хуком и промптом, окружение без чужого ключа.
    let log = env.log_lines();
    let argv: Vec<String> = serde_json::from_value(log[0]["argv"].clone()).unwrap();
    for a in ["--output-format", "--input-format", "--verbose", "--permission-prompt-tool=stdio", "--include-partial-messages", "--setting-sources=user,project,local"] {
        assert!(argv.iter().any(|x| x == a), "нет {a}: {argv:?}");
    }
    assert!(argv.iter().any(|a| a == "--allowedTools=mcp__agtx__list_projects"));
    assert!(argv.iter().any(|a| a == "--disallowedTools=Bash(git reset --hard*)"));
    let uploads = env.data().join("uploads").join("gearsmiths");
    assert!(argv.iter().any(|a| *a == format!("--add-dir={}", uploads.display())), "папка вложений в --add-dir");
    assert_eq!(log[0]["env"]["ANTHROPIC_API_KEY"], json!("must-not-leak"), "Fixed — ровно заданное окружение");
    assert_eq!(log[0]["env"]["CLAUDE_CODE_ENTRYPOINT"], "sdk-ts");
    let init_req = &log[1];
    assert_eq!(init_req["type"], "control_request");
    assert_eq!(init_req["request"]["subtype"], "initialize");
    assert_eq!(init_req["request"]["hooks"]["PreToolUse"][0], json!({ "matcher": "mcp__agtx__.*", "hookCallbackIds": ["hook_0"] }));
    assert_eq!(init_req["request"]["appendSystemPrompt"], "Тестовый промпт; координатор: false");
    assert_eq!(init_req["request"]["title"], "Тест");
    assert_eq!(log[2], json!({ "type": "user", "session_id": "", "message": { "role": "user", "content": "привет" }, "parent_tool_use_id": null }));
}

#[tokio::test]
async fn deltas_go_before_final_text() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "стрим", None, &[]).unwrap();
    let mut text = String::new();
    let start = until_item(&mut rx, "пустой блок стрима", |i| matches!(i, ChatItem::Assistant { streaming: true, .. })).await;
    let id = start.id().to_string();
    loop {
        match rx.recv().await.unwrap() {
            SessionEvent::Delta { id: d, text: t } => {
                assert_eq!(d, id);
                text.push_str(&t);
            }
            SessionEvent::Item { item: ChatItem::Assistant { id: i, text: final_text, streaming: false, .. } } => {
                assert_eq!(i, id, "финальный блок заменяет стримовый");
                assert_eq!(final_text, text);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(text, "echo: стрим (images: 0)");
}

#[tokio::test]
async fn permission_allow_deny_and_always() {
    let env = Env::new();
    let mut bus = env.manager.events();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();

    // ask → allow
    env.manager.send(&state.id, "bash git status", None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка", |i| matches!(i, ChatItem::Permission { .. })).await;
    match &card {
        ChatItem::Permission { tool_name, input, can_remember, remember_label, reason, description, status, tool_use_id, .. } => {
            assert_eq!(tool_name, "Bash");
            assert_eq!(input["command"], "git status");
            assert!(*can_remember);
            assert_eq!(remember_label.as_deref(), Some(&["git status".to_string()][..]));
            assert_eq!(reason.as_deref(), Some("fake reason"));
            assert_eq!(description.as_deref(), Some("fake tool call"));
            assert_eq!(*status, PermissionStatus::Pending);
            assert!(tool_use_id.as_deref().unwrap().starts_with("toolu-"));
        }
        _ => unreachable!(),
    }
    until_state(&mut rx, "waiting", |s| s.status == SessionStatus::Waiting).await;
    let waiting = loop {
        match bus.recv().await.unwrap() {
            ev @ ManagerEvent::PermissionWaiting { .. } => break ev,
            _ => continue,
        }
    };
    // Вход инструмента — целиком, как прислал CLI: из него уведомления берут суть вызова.
    let input = match &waiting {
        ManagerEvent::PermissionWaiting { input, .. } => input.clone(),
        _ => unreachable!(),
    };
    assert_eq!(input["command"], "git status");
    assert_eq!(
        waiting,
        ManagerEvent::PermissionWaiting {
            session_id: state.id.clone(),
            project_id: "gearsmiths".into(),
            task_key: None,
            session_title: "Тест".into(),
            what: "Bash: git status".into(),
            url: "#/p/gearsmiths".into(),
            tag: format!("perm:{}", state.id),
            request_id: permission_id(&card),
            tool_name: "Bash".into(),
            model: Some("fake-model".into()),
            dangerous: false,
            detail: "git status".into(),
            input,
            reason: Some("fake reason".into()),
            blocked_path: None,
            // Как кнопка «Разрешать всегда» в чате: «git status» панель умеет запомнить.
            can_remember: true,
            remember_label: vec!["git status".into()],
        }
    );
    env.manager.answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Allow { remember: None, answers: None, mode: None }).unwrap();
    let tool = until_item(&mut rx, "инструмент ok", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Ok, .. })).await;
    assert!(matches!(&tool, ChatItem::Tool { result: Some(r), .. } if r.contains("git status")));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let resp = env.responses().into_iter().find(|r| r["response"]["behavior"] == "allow").unwrap();
    assert_eq!(resp["subtype"], "success");
    assert_eq!(resp["response"]["updatedInput"], json!({ "command": "git status", "description": "fake" }));
    assert!(resp["response"]["toolUseID"].as_str().unwrap().starts_with("toolu-"));
    assert!(resp["response"].get("updatedPermissions").is_none());
    // повторно ответить нельзя
    assert!(env.manager.answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Deny { message: None }).is_err());

    // ask → deny с причиной
    env.manager.send(&state.id, "bash make deploy", None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка 2", |i| matches!(i, ChatItem::Permission { status: PermissionStatus::Pending, .. })).await;
    env.manager
        .answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Deny { message: Some("  не сейчас ".into()) })
        .unwrap();
    until_item(&mut rx, "карточка отклонена", |i| matches!(i, ChatItem::Permission { status: PermissionStatus::Denied, .. })).await;
    let tool = until_item(&mut rx, "инструмент error", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Error, .. })).await;
    assert!(matches!(&tool, ChatItem::Tool { result: Some(r), .. } if r == "не сейчас"));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    // пустая причина — текст по умолчанию
    env.manager.send(&state.id, "bash make x", None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка 3", |i| matches!(i, ChatItem::Permission { status: PermissionStatus::Pending, .. })).await;
    env.manager.answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Deny { message: Some(" ".into()) }).unwrap();
    let tool = until_item(&mut rx, "инструмент error 2", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Error, .. })).await;
    assert!(matches!(&tool, ChatItem::Tool { result: Some(r), .. } if r == "Пользователь отклонил это действие."));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;

    // ask → always: правило панели + предложение Claude Code
    env.manager.send(&state.id, "bash cargo test -p x", None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка 4", |i| matches!(i, ChatItem::Permission { status: PermissionStatus::Pending, .. })).await;
    env.manager
        .answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Allow { remember: Some(true), answers: None, mode: None })
        .unwrap();
    let notice = until_item(&mut rx, "запомнено", |i| matches!(i, ChatItem::Notice { .. })).await;
    assert!(matches!(&notice, ChatItem::Notice { level: NoticeLevel::Info, text, .. } if text == "Запомнено для проекта: cargo test"));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let rules: Value = serde_json::from_str(&std::fs::read_to_string(env.data().join("permissions.json")).unwrap()).unwrap();
    assert_eq!(rules, json!({ "gearsmiths": { "bash": ["cargo test"], "tools": [] } }));
    let resp = env.responses().into_iter().rev().find(|r| r["response"]["behavior"] == "allow").unwrap();
    assert_eq!(
        resp["response"]["updatedPermissions"],
        json!([{ "type": "addRules", "rules": [{ "toolName": "Bash" }], "behavior": "allow", "destination": "localSettings" }])
    );

    // то же правило — уже без карточки
    let before = env.manager.get(&state.id).unwrap().items().iter().filter(|i| matches!(i, ChatItem::Permission { .. })).count();
    env.manager.send(&state.id, "bash cargo test --all", None, &[]).unwrap();
    until_item(&mut rx, "без вопроса", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Ok, input, .. } if input["command"] == "cargo test --all")).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let after = env.manager.get(&state.id).unwrap().items().iter().filter(|i| matches!(i, ChatItem::Permission { .. })).count();
    assert_eq!(before, after);
}

#[tokio::test]
async fn ask_question_answers_and_mode_switch() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "ask", None, &[]).unwrap();
    let card = until_item(&mut rx, "вопрос", |i| matches!(i, ChatItem::Permission { .. })).await;
    match &card {
        ChatItem::Permission { questions: Some(q), remember_label: None, .. } => {
            assert_eq!(q[0].question, "Какой цвет?");
            assert_eq!(q[0].options[1].label, "Красный");
            assert!(!q[0].multi_select);
        }
        other => panic!("{other:?}"),
    }
    let answers = json!({ "Какой цвет?": "Синий" }).as_object().unwrap().clone();
    env.manager
        .answer_permission(
            &state.id,
            &permission_id(&card),
            PermissionAnswer::Allow { remember: None, answers: Some(answers), mode: Some(PermissionModeName::AcceptEdits) },
        )
        .unwrap();
    until_state(&mut rx, "режим", |s| s.permission_mode == Some(PermissionModeName::AcceptEdits)).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let resp = env.responses().into_iter().find(|r| r["response"]["behavior"] == "allow").unwrap();
    assert_eq!(resp["response"]["updatedInput"]["answers"], json!({ "Какой цвет?": "Синий" }));
    assert_eq!(resp["response"]["updatedPermissions"], json!([{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }]));
}

#[tokio::test]
async fn agtx_calls_denied() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    // Доски agtx больше нет: её инструменты отсекаются хуком, без карточки.
    env.manager.send(&state.id, "agtx any-board", None, &[]).unwrap();
    let tool = until_item(&mut rx, "отказ", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Error, .. })).await;
    assert!(matches!(&tool, ChatItem::Tool { result: Some(r), .. } if r.starts_with("Доски agtx больше нет")));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    assert!(!env.manager.get(&state.id).unwrap().items().iter().any(|i| matches!(i, ChatItem::Permission { .. })));
    let hook = env.responses().into_iter().next().unwrap();
    assert_eq!(hook["response"]["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(hook["response"]["hookSpecificOutput"]["permissionDecision"], "deny");
}

#[tokio::test]
async fn cli_cancels_permission() {
    let env = Env::new();
    let mut bus = env.manager.events();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "cancel", None, &[]).unwrap();
    let card = until_item(&mut rx, "отменена", |i| matches!(i, ChatItem::Permission { status: PermissionStatus::Cancelled, .. })).await;
    // Реестр «Ждут решения» узнаёт, что запрос больше не ждёт.
    let resolved = loop {
        match tokio::time::timeout(Duration::from_secs(5), bus.recv()).await.expect("PermissionResolved").unwrap() {
            ev @ ManagerEvent::PermissionResolved { .. } => break ev,
            _ => continue,
        }
    };
    assert_eq!(
        resolved,
        ManagerEvent::PermissionResolved { session_id: state.id.clone(), request_id: permission_id(&card), status: PermissionStatus::Cancelled }
    );
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let resp = env.responses().into_iter().find(|r| r["response"]["behavior"] == "deny").unwrap();
    assert_eq!(resp["response"]["message"], "Запрос отменён");
    assert!(env.manager.answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Deny { message: None }).is_err());
}

#[tokio::test]
async fn interrupt_and_set_mode() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.set_mode(&state.id, PermissionModeName::Plan).await.unwrap();
    until_state(&mut rx, "plan", |s| s.permission_mode == Some(PermissionModeName::Plan)).await;
    wait_log(&env.log, "set_permission_mode", |v| v["request"]["subtype"] == "set_permission_mode" && v["request"]["mode"] == "plan").await;

    env.manager.send(&state.id, "hang", None, &[]).unwrap();
    until_item(&mut rx, "печатает", |i| matches!(i, ChatItem::Assistant { streaming: true, .. })).await;
    env.manager.interrupt(&state.id).await.unwrap();
    let stopped = until_item(&mut rx, "стрим закрыт", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&stopped, ChatItem::Assistant { text, .. } if text == "working"));
    let result = until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    assert!(matches!(&result, ChatItem::Result { is_error: true, text: Some(t), .. } if t == "Interrupted by user"));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
}

#[tokio::test]
async fn set_model_on_the_fly() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.set_model(&state.id, Some("gpt-5".into())).await.unwrap();
    until_state(&mut rx, "gpt-5", |s| s.model.as_deref() == Some("gpt-5")).await;
    wait_log(&env.log, "set_model", |v| v["request"]["subtype"] == "set_model" && v["request"]["model"] == "gpt-5").await;
    env.manager.send(&state.id, "model?", None, &[]).unwrap();
    let reply = until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&reply, ChatItem::Assistant { text, .. } if text == "model: gpt-5"), "{reply:?}");
    // Ответила другая модель («авто» прокси): состояние сессии показывает её.
    env.manager.send(&state.id, "resolve", None, &[]).unwrap();
    until_state(&mut rx, "ответившая модель", |s| s.model.as_deref() == Some("cursor/gpt-5")).await;
    // Без модели поле не передаётся (как setModel(undefined) в SDK).
    env.manager.set_model(&state.id, None).await.unwrap();
    wait_log(&env.log, "set_model без модели", |v| v["request"]["subtype"] == "set_model" && v["request"].get("model").is_none()).await;
}

#[tokio::test]
async fn crash_reports_error_with_stderr() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "crash", None, &[]).unwrap();
    let notice = until_item(&mut rx, "ошибка", |i| matches!(i, ChatItem::Notice { level: NoticeLevel::Error, .. })).await;
    match &notice {
        ChatItem::Notice { text, .. } => {
            assert!(text.starts_with("Claude Code завершился с ошибкой: Claude Code process exited with code 3"), "{text}");
            assert!(text.contains("fatal: fake crash"));
        }
        _ => unreachable!(),
    }
    let st = until_state(&mut rx, "error", |s| s.status == SessionStatus::Error).await;
    assert_eq!(st.error.as_deref(), Some("Claude Code process exited with code 3"));
    assert!(env.manager.send(&state.id, "ещё", None, &[]).is_err());
}

#[tokio::test]
async fn attachments_go_as_lines_and_image_blocks() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    let b64 = base64::engine::general_purpose::STANDARD;
    let files = vec![
        IncomingAttachment { name: "shot.png".into(), mime: "image/png".into(), data: b64.encode(b"\x89PNGfake") },
        IncomingAttachment { name: "log.txt".into(), mime: "text/plain".into(), data: b64.encode("строка") },
    ];
    env.manager.send(&state.id, "смотри", Some("<desk-context>задача</desk-context>"), &files).unwrap();
    let user = until_item(&mut rx, "user", |i| matches!(i, ChatItem::User { .. })).await;
    match &user {
        ChatItem::User { text, with_context: true, attachments: Some(a), .. } => {
            assert_eq!(text, "смотри");
            assert_eq!(a.len(), 2);
            assert!(a[0].image && !a[1].image);
            assert!(a[0].url.starts_with("/api/claude/uploads/gearsmiths/"));
        }
        other => panic!("{other:?}"),
    }
    until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, text, .. } if text.contains("images: 1"))).await;
    let sent = env.log_lines().into_iter().find(|v| v["type"] == "user").unwrap();
    let content = sent["message"]["content"].as_array().unwrap();
    let body = content[0]["text"].as_str().unwrap();
    assert!(body.starts_with("<desk-context>задача</desk-context>\n\nсмотри\n\n[Вложение: shot.png — /"), "{body}");
    assert!(body.contains("[Вложение: log.txt — "));
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["media_type"], "image/png");
    assert!(env.manager.send(&state.id, "   ", None, &[]).is_err(), "пустое сообщение");
}

#[tokio::test]
async fn resume_loads_history_and_reuses_running() {
    let env = Env::new();
    let sid = "275adeb5-1120-417d-9d3e-da4b2e5f217c";
    let work = env.dir.path().join("work");
    // Транскрипт настоящего CLI в папке проекта, как у Claude Code.
    let proj = env.dir.path().join("claude").join("projects").join(desk_claude::history::project_slug(&work.display().to_string()));
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/transcript_bash.jsonl"), proj.join(format!("{sid}.jsonl"))).unwrap();
    // Запись, оставленная TS-панелью: координатор, своя рабочая папка.
    std::fs::create_dir_all(env.data()).unwrap();
    std::fs::write(
        env.data().join("sessions.json"),
        serde_json::to_string_pretty(&json!([{ "sdkSessionId": sid, "projectId": "gearsmiths", "taskKey": "issue:7", "cwd": work, "coordinator": true, "title": "Старая", "createdAt": "2026-01-01T00:00:00.000Z", "lastActiveAt": "2026-01-01T00:00:00.000Z" }])).unwrap(),
    )
    .unwrap();
    env.manager.store().reload();

    let req = CreateSession {
        project_id: "gearsmiths".into(),
        task_key: Some("issue:7".into()),
        title: "Старая".into(),
        resume: Some(sid.into()),
        ..Default::default()
    };
    let state = env.manager.create(req.clone()).await.unwrap();
    assert!(state.coordinator, "координатор — из sessions.json");
    assert_eq!(state.sdk_session_id.as_deref(), Some(sid));
    let items = env.manager.get(&state.id).unwrap().items();
    assert!(matches!(&items[0], ChatItem::User { text, .. } if text.starts_with("Run the shell command")));
    assert!(items.iter().any(|i| matches!(i, ChatItem::Tool { name, status: ToolStatus::Ok, .. } if name == "Bash")));
    assert!(items.iter().any(|i| matches!(i, ChatItem::Assistant { text, .. } if text == "Done.")));
    assert!(matches!(items.last().unwrap(), ChatItem::Notice { text, .. } if text == "Сессия продолжена: Claude помнит разговор выше."));

    // тот же resume — та же сессия, второй процесс не запускается
    let again = env.manager.create(req).await.unwrap();
    assert_eq!(again.id, state.id);

    let log = wait_log(&env.log, "argv", |v| v.get("argv").is_some()).await;
    let argv: Vec<String> = serde_json::from_value(log["argv"].clone()).unwrap();
    assert!(argv.contains(&format!("--resume={sid}")));
    let init = wait_log(&env.log, "initialize", |v| v["request"]["subtype"] == "initialize").await;
    assert!(init["request"].get("title").is_none(), "у продолжения заголовок не задаётся");
    assert_eq!(init["request"]["appendSystemPrompt"], "Тестовый промпт; координатор: true");

    // координатор не закрывается по простою
    assert!(env.manager.close_idle(Duration::ZERO).is_empty());
}

#[tokio::test]
async fn idle_close_and_close() {
    let env = Env::new();
    let a = env.create().await;
    let b = env.create().await;
    let rx_b = env.manager.subscribe_channel(&b.id).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(env.manager.close_idle(Duration::from_secs(3600)).is_empty(), "свежие не закрываются");
    let closed = env.manager.close_idle(Duration::ZERO);
    assert_eq!(closed, vec![a.id.clone()], "с открытой вкладкой не закрывается");
    assert!(env.manager.get(&a.id).is_none());
    drop(rx_b);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(env.manager.close_idle(Duration::ZERO), vec![b.id.clone()], "вкладку закрыли — закрывается");

    let c = env.create().await;
    let session = env.manager.get(&c.id).unwrap();
    let mut rx = session.subscribe_channel();
    env.manager.close(&c.id);
    until_state(&mut rx, "closed", |s| s.status == SessionStatus::Closed).await;
    assert!(session.send("x", None, &[]).is_err());
    assert!(env.manager.active(None, None).is_empty());
}

#[tokio::test]
async fn trusted_project_skips_safe_cards_but_asks_dangerous() {
    let env = Env::trusted();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();

    // Обычная команда в проекте с autonomy — без карточки.
    env.manager.send(&state.id, "bash git status", None, &[]).unwrap();
    let item = until_item(&mut rx, "инструмент или карточка", |i| {
        matches!(i, ChatItem::Permission { .. } | ChatItem::Tool { status: ToolStatus::Ok, .. })
    })
    .await;
    assert!(matches!(item, ChatItem::Tool { .. }), "карточки быть не должно: {item:?}");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;

    // Опасная — карточка, как обычно.
    env.manager.send(&state.id, "bash sudo rm -rf /etc/nginx", None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка", |i| matches!(i, ChatItem::Permission { .. })).await;
    assert!(matches!(&card, ChatItem::Permission { tool_name, .. } if tool_name == "Bash"));
}

/// Катастрофическая команда: отказ без карточки в любом режиме и при любом правиле (`hard_deny`).
async fn assert_hard_denied(env: &Env, state: &SessionState, rx: &mut tokio::sync::mpsc::UnboundedReceiver<SessionEvent>, cmd: &str) {
    let before = env.manager.get(&state.id).unwrap().items().iter().filter(|i| matches!(i, ChatItem::Permission { .. })).count();
    env.manager.send(&state.id, &format!("bash {cmd}"), None, &[]).unwrap();
    // Заметка владельцу — в момент отказа, до результата инструмента.
    let notice = until_item(rx, "заметка", |i| matches!(i, ChatItem::Notice { text, .. } if text.contains("запретила команду"))).await;
    assert!(matches!(notice, ChatItem::Notice { level: NoticeLevel::Error, .. }));
    let denied = until_item(rx, "отказ", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Denied | ToolStatus::Error, result: Some(_), .. })).await;
    assert!(matches!(&denied, ChatItem::Tool { result: Some(r), .. } if r.contains("hard-deny list")), "{denied:?}");
    until_state(rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let after = env.manager.get(&state.id).unwrap().items().iter().filter(|i| matches!(i, ChatItem::Permission { .. })).count();
    assert_eq!(before, after, "карточки быть не должно");
}

#[tokio::test]
async fn hard_deny_in_auto_mode_without_card() {
    // Авто-режим: CLI не спрашивает can_use_tool — запрет держит хук PreToolUse.
    let env = Env::trusted();
    let state = env
        .manager
        .create(CreateSession {
            project_id: "gearsmiths".into(),
            title: "Тест".into(),
            permission_mode: Some(PermissionModeName::Auto),
            ..Default::default()
        })
        .await
        .unwrap();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    assert_hard_denied(&env, &state, &mut rx, "sudo rm -rf --no-preserve-root /").await;
    assert_hard_denied(&env, &state, &mut rx, "bash -c 'dd if=/dev/zero of=/dev/sda'").await;
    // Режим не сброшен в default: отказ хука — не сбой классификатора.
    assert_eq!(env.manager.get(&state.id).unwrap().state().permission_mode, Some(PermissionModeName::Auto));
}

#[tokio::test]
async fn hard_deny_beats_project_autonomy() {
    // Проект «в рамках проекта — без вопросов» (режим default, can_use_tool): запрет всё равно первым.
    let env = Env::trusted();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    assert_hard_denied(&env, &state, &mut rx, "rm -rf ~").await;
    assert_hard_denied(&env, &state, &mut rx, ":(){ :|:& };:").await;
    // Обычная команда проходит, как раньше.
    env.manager.send(&state.id, "bash git status", None, &[]).unwrap();
    until_item(&mut rx, "без вопроса", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Ok, input, .. } if input["command"] == "git status")).await;
}

#[tokio::test]
async fn trusted_project_starts_cli_in_default_not_settings_mode() {
    // Без явного режима проект с autonomy не должен брать `defaultMode` из настроек CLI (там может быть «auto»).
    let env = Env::trusted();
    let state = env.create().await;
    assert_eq!(state.permission_mode, Some(PermissionModeName::Default));
    let argv = wait_log(&env.log, "argv", |v| v.get("argv").is_some()).await;
    assert!(argv["argv"].as_array().unwrap().iter().any(|a| a == "--permission-mode=default"), "{argv}");

    // Обычный проект — как раньше: режим решают настройки Claude Code.
    let plain = Env::new();
    plain.create().await;
    let argv = wait_log(&plain.log, "argv", |v| v.get("argv").is_some()).await;
    assert!(!argv["argv"].as_array().unwrap().iter().any(|a| a.as_str().unwrap().starts_with("--permission-mode")), "{argv}");
}

#[tokio::test]
async fn classifier_outage_in_auto_mode_falls_back_once() {
    let env = Env::trusted();
    let state = env
        .manager
        .create(CreateSession {
            project_id: "gearsmiths".into(),
            title: "Тест".into(),
            permission_mode: Some(PermissionModeName::Auto),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(state.permission_mode, Some(PermissionModeName::Auto));
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    let cmd = "godot --headless --path . res://tests/smoke_test.tscn > /tmp/em_smoke.log 2>&1; echo \"exit=$?\"";

    // Классификатор не ответил: CLI отказал сам, до can_use_tool.
    env.manager.send(&state.id, &format!("bash {cmd}"), None, &[]).unwrap();
    let denied = until_item(&mut rx, "отказ", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Denied | ToolStatus::Error, result: Some(_), .. })).await;
    assert!(matches!(&denied, ChatItem::Tool { result: Some(r), .. } if r.contains("auto mode cannot determine")), "{denied:?}");
    let notice = until_item(&mut rx, "заметка", |i| matches!(i, ChatItem::Notice { text, .. } if text.contains("Классификатор"))).await;
    assert!(matches!(notice, ChatItem::Notice { level: NoticeLevel::Info, .. }));
    until_state(&mut rx, "default", |s| s.permission_mode == Some(PermissionModeName::Default)).await;
    wait_log(&env.log, "set_permission_mode default", |v| {
        v["request"]["subtype"] == "set_permission_mode" && v["request"]["mode"] == "default"
    })
    .await;
    wait_log(&env.log, "записка модели", |v| {
        v["type"] == "user" && v["message"]["content"][0]["text"].as_str().is_some_and(|t| t.contains("служебная записка"))
    })
    .await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;

    // Повтор того же вызова идёт через can_use_tool и проходит по правилам проекта, без карточки.
    env.manager.send(&state.id, &format!("bash {cmd}"), None, &[]).unwrap();
    let item = until_item(&mut rx, "инструмент или карточка", |i| {
        matches!(i, ChatItem::Permission { .. } | ChatItem::Tool { status: ToolStatus::Ok, .. })
    })
    .await;
    assert!(matches!(item, ChatItem::Tool { .. }), "карточки быть не должно: {item:?}");
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    // Записка ушла модели ровно один раз.
    let notes = env
        .log_lines()
        .iter()
        .filter(|v| v["type"] == "user" && v["message"]["content"][0]["text"].as_str().is_some_and(|t| t.contains("служебная записка")))
        .count();
    assert_eq!(notes, 1);
}

#[tokio::test]
async fn safety_check_in_auto_mode_asks_owner_once_then_returns_to_auto() {
    // Хозяин просит удалить папку на рабочем столе. Проверка безопасности CLI в авто-режиме отказывает
    // молча (без can_use_tool) — панель уводит сессию в default, модель повторяет вызов, владелец
    // получает ровно одну опасную карточку, после «разрешить» папки нет, режим снова «Авто».
    let env = Env::trusted();
    let garden = env.dir.path().join("Desktop/garden");
    std::fs::create_dir_all(&garden).unwrap();
    std::fs::write(garden.join("a.txt"), "hi").unwrap();
    let mut bus = env.manager.events();
    let state = env
        .manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Тест".into(), permission_mode: Some(PermissionModeName::Auto), ..Default::default() })
        .await
        .unwrap();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();

    env.manager.send(&state.id, &format!("rm {}", garden.display()), None, &[]).unwrap();
    let denied = until_item(&mut rx, "отказ", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Denied | ToolStatus::Error, result: Some(_), .. })).await;
    assert!(matches!(&denied, ChatItem::Tool { result: Some(r), .. } if r.contains("safety check")), "{denied:?}");
    until_item(&mut rx, "заметка", |i| matches!(i, ChatItem::Notice { text, .. } if text.contains("проверка безопасности"))).await;
    wait_log(&env.log, "set_permission_mode default", |v| v["request"]["subtype"] == "set_permission_mode" && v["request"]["mode"] == "default").await;

    // Модель повторяет вызов по записке: карточка с причиной проверки — опасная, только владельцу.
    let card = until_item(&mut rx, "карточка", |i| matches!(i, ChatItem::Permission { .. })).await;
    assert!(matches!(&card, ChatItem::Permission { reason: Some(r), .. } if r.contains("Dangerous rm")), "{card:?}");
    let dangerous = loop {
        if let ManagerEvent::PermissionWaiting { dangerous, .. } = bus.recv().await.unwrap() {
            break dangerous;
        }
    };
    assert!(dangerous, "повтор после проверки безопасности решает только владелец");
    assert!(garden.exists());
    env.manager.answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Allow { remember: None, answers: None, mode: None }).unwrap();
    until_item(&mut rx, "удалено", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Ok, .. })).await;
    assert!(!garden.exists(), "папка удалена после одного «разрешить»");
    until_state(&mut rx, "снова авто", |s| s.permission_mode == Some(PermissionModeName::Auto)).await;
    wait_log(&env.log, "set_permission_mode auto", |v| v["request"]["subtype"] == "set_permission_mode" && v["request"]["mode"] == "auto").await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;

    let lines = env.log_lines();
    let notes = lines.iter().filter(|v| v["type"] == "user" && v["message"]["content"].to_string().contains("Отказ выше дала встроенная проверка безопасности")).count();
    assert_eq!(notes, 1, "записка модели — один раз");
    let cards = env.responses().iter().filter(|r| r["response"]["behavior"].is_string()).count();
    assert_eq!(cards, 1, "ровно одно решение по can_use_tool");
}

#[tokio::test]
async fn safety_check_outside_auto_mode_is_left_to_the_cli() {
    // В обычном режиме CLI сам спрашивает через can_use_tool: панель режим не трогает, а решают
    // правила проекта (здесь папка во временном каталоге — без карточки) или карточка.
    let env = Env::new();
    let garden = env.dir.path().join("Desktop/garden");
    std::fs::create_dir_all(&garden).unwrap();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, &format!("rm {}", garden.display()), None, &[]).unwrap();
    let card = until_item(&mut rx, "карточка", |i| matches!(i, ChatItem::Permission { .. })).await;
    env.manager.answer_permission(&state.id, &permission_id(&card), PermissionAnswer::Deny { message: None }).unwrap();
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    assert!(garden.exists());
    assert!(!env.log_lines().iter().any(|v| v["request"]["subtype"] == "set_permission_mode"));
    assert!(!env.log_lines().iter().any(|v| v["message"]["content"].to_string().contains("Отказ выше дала встроенная проверка безопасности")));
}

#[tokio::test]
async fn snapshot_sends_tail_and_older_items_page_back() {
    use desk_claude::session::SNAPSHOT_ITEMS;
    let env = Env::new();
    let total = SNAPSHOT_ITEMS + 150;
    let history: Vec<ChatItem> = (0..total)
        .map(|i| ChatItem::Notice { id: format!("n{i}"), ts: format!("2026-01-01T00:00:{:02}.000Z", i % 60), level: NoticeLevel::Info, text: format!("{i}") })
        .collect();
    let state = env
        .manager
        .create(CreateSession { project_id: "gearsmiths".into(), title: "Длинная".into(), history: Some(history), ..Default::default() })
        .await
        .unwrap();
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    let Some(SessionEvent::Snapshot { items, older, .. }) = rx.recv().await else { panic!("первым — снимок") };
    assert_eq!(items.len(), SNAPSHOT_ITEMS);
    assert_eq!(older, 150);
    assert_eq!(items[0].id(), "n150");
    assert_eq!(items.last().unwrap().id(), format!("n{}", total - 1));

    // Страницы старого — подряд, без пропусков и повторов.
    let (page, left) = env.manager.items_before(&state.id, "n150", 100).unwrap();
    assert_eq!((page.len(), left), (100, 50));
    assert_eq!((page[0].id(), page[99].id()), ("n50", "n149"));
    let (page, left) = env.manager.items_before(&state.id, "n50", 100).unwrap();
    assert_eq!((page.len(), left), (50, 0));
    assert_eq!(page[0].id(), "n0");
    let (page, left) = env.manager.items_before(&state.id, "нет-такого", 100).unwrap();
    assert!(page.is_empty() && left == 0);
    assert!(env.manager.items_before("нет-сессии", "n50", 10).is_err());

    // Короткая лента — целиком, older = 0 (в JSON поля нет, как у TS-сервера).
    let short = env.create().await;
    let mut rx = env.manager.subscribe_channel(&short.id).unwrap();
    let snap = rx.recv().await.unwrap();
    assert!(matches!(&snap, SessionEvent::Snapshot { older: 0, .. }));
    assert!(serde_json::to_value(&snap).unwrap().get("older").is_none());
}

#[tokio::test]
async fn concurrent_resume_starts_one_process() {
    let env = Env::new();
    let sid = "9f1c2d3e-0000-4000-8000-000000000001";
    let req = CreateSession { project_id: "gearsmiths".into(), title: "Дважды".into(), resume: Some(sid.into()), ..Default::default() };
    // Окно и телефон (или автопродолжение после сброса лимита) жмут «продолжить» одновременно.
    let (a, b) = tokio::join!(env.manager.create(req.clone()), env.manager.create(req.clone()));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.id, b.id, "один разговор — один процесс");
    assert_eq!(env.manager.active(None, None).len(), 1);
    // CLI выдал новый id — «продолжить» по старому всё равно попадает в ту же сессию.
    let again = env.manager.create(req).await.unwrap();
    assert_eq!(again.id, a.id);
}

/// Очистка панелью (`begin_clear` → `clear_context` → `end_clear`): сообщение владельца видно в ленте
/// сразу («в очереди»), `/clear` идёт служебным ходом без пузыря и итога, а сообщение уходит после
/// него с передачей дел в начале.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_clear_shows_message_at_once_and_sends_it_after_clear() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    assert!(matches!(rx.recv().await, Some(SessionEvent::Snapshot { .. })));
    env.manager.send(&state.id, "привет", None, &[]).unwrap();
    let first = until_state(&mut rx, "id разговора", |s| s.sdk_session_id.is_some()).await.sdk_session_id.unwrap();
    until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;

    env.manager.begin_clear(&state.id).unwrap();
    env.manager.send(&state.id, "после очистки", None, &[]).unwrap();
    let queued = until_item(&mut rx, "пузырь в очереди", |i| matches!(i, ChatItem::User { text, .. } if text == "после очистки")).await;
    assert!(matches!(&queued, ChatItem::User { queued: Some(true), .. }), "{queued:?}");
    assert!(env.manager.queue_send_now(&state.id, queued.id()).is_err(), "«отправить сейчас» во время очистки нельзя");

    env.manager.clear_context(&state.id).unwrap();
    until_state(&mut rx, "новый id разговора", |s| s.sdk_session_id.as_deref().is_some_and(|x| x != first)).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let (snap, _) = env.manager.subscribe(&state.id).unwrap();
    let SessionEvent::Snapshot { items, .. } = snap else { panic!() };
    let at = items.iter().position(|i| i.id() == queued.id()).unwrap();
    assert!(!items[at..].iter().any(|i| matches!(i, ChatItem::Result { .. } | ChatItem::User { .. }) && i.id() != queued.id()), "служебный /clear в ленте: {:?}", &items[at..]);

    env.manager.end_clear(&state.id, Some("ПЕРЕДАЧА ДЕЛ".into())).unwrap();
    let reply = until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(&reply, ChatItem::Assistant { text, .. } if text.contains("после очистки")), "{reply:?}");
    wait_log(&env.log, "передача дел в начале сообщения", |v| {
        let s = v.to_string();
        v["type"] == "user" && s.find("ПЕРЕДАЧА ДЕЛ").zip(s.find("после очистки")).is_some_and(|(h, m)| h < m)
    })
    .await;
    let (snap, _) = env.manager.subscribe(&state.id).unwrap();
    let SessionEvent::Snapshot { items, .. } = snap else { panic!() };
    assert!(items.iter().any(|i| matches!(i, ChatItem::User { text, queued: None, .. } if text == "после очистки")), "отметка «в очереди» снята");
}

/// `/clear` — тот же процесс и тот же чат: id разговора у CLI новый, контекст сброшен, сессия живая.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clear_keeps_the_same_session_with_new_conversation_id() {
    let env = Env::new();
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    assert!(matches!(rx.recv().await, Some(SessionEvent::Snapshot { .. })));
    env.manager.send(&state.id, "привет", None, &[]).unwrap();
    let first = until_state(&mut rx, "id разговора", |s| s.sdk_session_id.is_some()).await.sdk_session_id.unwrap();
    until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;

    env.manager.send(&state.id, "/clear", None, &[]).unwrap();
    let second = until_state(&mut rx, "новый id разговора", |s| s.sdk_session_id.as_deref().is_some_and(|x| x != first)).await.sdk_session_id.unwrap();
    until_item(&mut rx, "result /clear", |i| matches!(i, ChatItem::Result { .. })).await;
    let idle = until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    assert_eq!((idle.id.as_str(), idle.sdk_session_id.as_deref()), (state.id.as_str(), Some(second.as_str())));
    assert!(idle.context_tokens.is_none());

    // Чат работает дальше, в той же сессии.
    env.manager.send(&state.id, "после очистки", None, &[]).unwrap();
    let item = until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { streaming: false, .. })).await;
    assert!(matches!(item, ChatItem::Assistant { text, .. } if text.contains("после очистки")));
    // Оба id — записи списка чатов (прежний открывается выше в ленте).
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(env.data().join("sessions.json")).unwrap()).unwrap();
    assert!(raw.as_array().unwrap().iter().any(|r| r["sdkSessionId"] == json!(second)), "{raw}");
}
