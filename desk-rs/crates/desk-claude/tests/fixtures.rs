//! Разбор записей настоящего `claude` 2.1.322 (tests/fixtures, пути обезличены) и JSON панели.

mod common;

use common::*;
use desk_claude::history::history_from_jsonl;
use desk_claude::protocol::{CliMessage, IncomingRequest};
use desk_claude::{
    ChatItem, CreateSession, NoticeLevel, PermissionAnswer, PermissionModeName, PermissionStatus, SessionEvent, SessionState,
    SessionStatus, ToolStatus,
};
use serde_json::{json, Value};

const STREAM_BASH: &str = include_str!("fixtures/stream_bash.jsonl");
const STREAM_PARALLEL: &str = include_str!("fixtures/stream_parallel.jsonl");
const TRANSCRIPT_BASH: &str = include_str!("fixtures/transcript_bash.jsonl");
const TRANSCRIPT_PARALLEL: &str = include_str!("fixtures/transcript_parallel.jsonl");

#[test]
fn every_real_line_parses() {
    for (name, text) in [("bash", STREAM_BASH), ("parallel", STREAM_PARALLEL)] {
        let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let m = CliMessage::parse(line).unwrap_or_else(|e| panic!("{name}: {e}\n{line}"));
            // Процесс разбирает строку один раз в `Value` и уже из него берёт сообщение.
            let via_value = CliMessage::from_value(serde_json::from_str(line).unwrap()).unwrap();
            assert_eq!(via_value, m, "{name}: {line}");
            let kind = match &m {
                CliMessage::System(s) if s.subtype == "init" => {
                    assert!(s.session_id.is_some() && s.model.is_some() && s.mcp_servers.is_some());
                    assert_eq!(s.mode(), Some(PermissionModeName::Default));
                    "init"
                }
                CliMessage::System(_) => "system",
                CliMessage::Assistant(a) => {
                    assert!(a.message.content.is_array());
                    "assistant"
                }
                CliMessage::User(_) => "user",
                CliMessage::Result(r) => {
                    assert_eq!(r.subtype, "success");
                    assert!(r.total_cost_usd.unwrap() > 0.0);
                    assert!(!r.extra.is_empty(), "лишние поля сохраняются в extra");
                    "result"
                }
                CliMessage::StreamEvent(_) => "stream",
                CliMessage::ControlRequest(r) => match r.typed().unwrap() {
                    IncomingRequest::CanUseTool(c) => {
                        assert_eq!(c.tool_name, "Bash");
                        assert!(c.tool_use_id.is_some());
                        assert!(c.permission_suggestions.as_ref().is_some_and(|s| !s.is_empty()));
                        "can_use_tool"
                    }
                    IncomingRequest::HookCallback(h) => {
                        assert_eq!(h.input["hook_event_name"], "PreToolUse");
                        "hook_callback"
                    }
                    IncomingRequest::Other => "other_request",
                },
                CliMessage::ControlResponse(_) => "control_response",
                CliMessage::ControlCancelRequest(_) => "cancel",
                CliMessage::Other => "other",
            };
            *kinds.entry(kind).or_default() += 1;
        }
        for k in ["init", "assistant", "user", "result", "stream", "hook_callback", "control_response", "other"] {
            assert!(kinds.contains_key(k), "{name}: нет {k} в {kinds:?}");
        }
    }
    assert!(STREAM_BASH.contains("\"can_use_tool\""));
}

/// Запись настоящего CLI, проигранная поддельным: сессия ведёт себя как с настоящим.
#[tokio::test]
async fn replay_real_bash_turn() {
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/stream_bash.jsonl");
    let env = Env::with(vec![("FAKE_CLAUDE_REPLAY".into(), fixture.into())]);
    let state = env.create().await;
    let mut rx = env.manager.subscribe_channel(&state.id).unwrap();
    env.manager.send(&state.id, "go", None, &[]).unwrap();
    let st = until_state(&mut rx, "init", |s| s.sdk_session_id.is_some()).await;
    assert_eq!(st.sdk_session_id.as_deref(), Some("275adeb5-1120-417d-9d3e-da4b2e5f217c"));
    assert_eq!(st.model.as_deref(), Some("claude-haiku-5-5"));
    let card = until_item(&mut rx, "карточка", |i| matches!(i, ChatItem::Permission { .. })).await;
    let ChatItem::Permission { id, tool_name, input, can_remember, remember_label, tool_use_id, .. } = &card else { unreachable!() };
    assert_eq!(tool_name, "Bash");
    assert_eq!(input["command"], "echo fixture-ok > note.txt");
    assert!(*can_remember);
    assert_eq!(*remember_label, None, "запись в файл не запоминается");
    assert_eq!(tool_use_id.as_deref(), Some("toolu_01EZs6sV54MwbKmLwK17h8Za"));
    // хук (зарегистрирован как hook_0) пропустил Bash: он не про agtx
    let hook = env.responses().into_iter().next().unwrap();
    assert_eq!(hook, json!({ "subtype": "success", "request_id": "5b8b9ea8-1517-41d0-a872-71aeff05984f", "response": {} }));
    env.manager.answer_permission(&state.id, id, PermissionAnswer::Allow { remember: None, answers: None, mode: None }).unwrap();
    let tool = until_item(&mut rx, "результат", |i| matches!(i, ChatItem::Tool { status: ToolStatus::Ok, .. })).await;
    assert!(matches!(&tool, ChatItem::Tool { result: Some(r), name, .. } if r == "(Bash completed with no output)" && name == "Bash"));
    until_item(&mut rx, "ответ", |i| matches!(i, ChatItem::Assistant { text, streaming: false, .. } if text == "Done.")).await;
    let result = until_item(&mut rx, "result", |i| matches!(i, ChatItem::Result { .. })).await;
    assert!(matches!(result, ChatItem::Result { cost_usd, turns: 2, duration_ms: 7002, is_error: false, .. } if (cost_usd - 0.00598618).abs() < 1e-12));
    until_state(&mut rx, "idle", |s| s.status == SessionStatus::Idle).await;
    let allow = env.responses().into_iter().find(|r| r["request_id"] == "8af06300-c237-4be0-ab5c-3b30cba23f0d").unwrap();
    assert_eq!(allow["response"]["toolUseID"], "toolu_01EZs6sV54MwbKmLwK17h8Za");
    // В ленте нет пустых «печатающихся» блоков и лишних элементов.
    let items = env.manager.get(&state.id).unwrap().items();
    assert!(!items.iter().any(|i| matches!(i, ChatItem::Assistant { streaming: true, .. })));
    assert_eq!(items.iter().filter(|i| matches!(i, ChatItem::Tool { .. })).count(), 1);
}

#[test]
fn history_from_real_transcripts() {
    let items = history_from_jsonl(TRANSCRIPT_BASH, None);
    let kinds: Vec<&str> = items
        .iter()
        .map(|i| match i {
            ChatItem::User { .. } => "user",
            ChatItem::Assistant { .. } => "assistant",
            ChatItem::Tool { .. } => "tool",
            ChatItem::Thinking { .. } => "thinking",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, vec!["user", "tool", "assistant"]);
    assert!(matches!(&items[0], ChatItem::User { id, ts, .. } if id.starts_with("u:") && ts.starts_with("2026-11-10T")));
    assert!(matches!(&items[1], ChatItem::Tool { status: ToolStatus::Ok, result: Some(r), .. } if r == "(Bash completed with no output)"));

    let items = history_from_jsonl(TRANSCRIPT_PARALLEL, None);
    let tools: Vec<_> = items.iter().filter(|i| matches!(i, ChatItem::Tool { status: ToolStatus::Ok, .. })).collect();
    assert_eq!(tools.len(), 2);
    assert!(matches!(items.last().unwrap(), ChatItem::Assistant { text, .. } if text.starts_with("I ran both commands")));
}

#[test]
fn history_branches_meta_and_unfinished_tools() {
    let lines = [
        json!({ "type": "user", "uuid": "u1", "parentUuid": null, "timestamp": "2026-01-01T00:00:00.000Z", "message": { "role": "user", "content": "<desk-context>ctx</desk-context>\n\nсделай\n[Вложение: a.png — /nowhere/a.png]" } }),
        json!({ "type": "user", "uuid": "cs", "parentUuid": "u1", "isCompactSummary": true, "isVisibleInTranscriptOnly": true, "message": { "role": "user", "content": "This session is being continued from a previous conversation" } }),
        json!({ "type": "user", "uuid": "m1", "parentUuid": "cs", "isMeta": true, "message": { "role": "user", "content": "мета" } }),
        json!({ "type": "assistant", "uuid": "a1", "parentUuid": "m1", "message": { "id": "M", "content": [{ "type": "thinking", "thinking": "  думаю  " }, { "type": "tool_use", "id": "t1", "name": "Read", "input": { "file_path": "/x" } }] } }),
        json!({ "type": "assistant", "uuid": "a2", "parentUuid": "a1", "message": { "id": "M", "content": [{ "type": "tool_use", "id": "t2", "name": "Grep", "input": {} }] } }),
        // результат первого вызова — отдельной веткой от a1
        json!({ "type": "user", "uuid": "r1", "parentUuid": "a1", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": [{ "type": "text", "text": "файл" }, { "type": "image" }] }] } }),
        json!({ "type": "user", "uuid": "r2", "parentUuid": "a2", "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t2", "content": "нет", "is_error": true }] } }),
        json!({ "type": "assistant", "uuid": "s1", "parentUuid": "r2", "isSidechain": true, "message": { "id": "S", "content": [{ "type": "text", "text": "сайдчейн" }] } }),
        json!({ "type": "user", "uuid": "c1", "parentUuid": "r2", "message": { "role": "user", "content": "<system-reminder>x</system-reminder>" } }),
        json!({ "type": "assistant", "uuid": "a3", "parentUuid": "c1", "message": { "id": "N", "content": [{ "type": "text", "text": "готово" }, { "type": "tool_use", "id": "t3", "name": "Bash", "input": {} }] } }),
        json!({ "type": "progress", "uuid": "p1", "parentUuid": "a3" }),
    ];
    let text = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\nне json\n";
    let items = history_from_jsonl(&text, None);
    let summary: Vec<String> = items
        .iter()
        .map(|i| match i {
            ChatItem::User { text, with_context, .. } => format!("user:{text}:{with_context}"),
            ChatItem::Thinking { text, .. } => format!("thinking:{text}"),
            ChatItem::Tool { name, status, result, .. } => format!("tool:{name}:{status:?}:{}", result.clone().unwrap_or_default()),
            ChatItem::Assistant { text, .. } => format!("assistant:{text}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            "user:сделай:true",
            "thinking:думаю",
            "tool:Read:Ok:файл\n[изображение]",
            "tool:Grep:Error:нет",
            "assistant:готово",
            "tool:Bash:Error:Нет результата (сессия прервана)",
        ]
    );
}

/// Как пишет CLI при сжатии: граница — корень, последние сообщения переносятся за сводку
/// (preservedSegment). История — весь разговор, и до сжатия тоже, без сводки.
#[test]
fn history_continues_through_compaction() {
    let user = |uuid: &str, parent: Option<&str>, text: &str| json!({ "type": "user", "uuid": uuid, "parentUuid": parent, "message": { "role": "user", "content": text } });
    let reply = |uuid: &str, parent: &str, text: &str| json!({ "type": "assistant", "uuid": uuid, "parentUuid": parent, "message": { "id": uuid, "content": [{ "type": "text", "text": text }] } });
    let lines = [
        user("u0", None, "13-е"),
        reply("a0", "u0", "ответ 13-го"),
        user("u1", Some("a0"), "14-е"),
        reply("a1", "u1", "ответ 14-го"),
        json!({ "type": "system", "subtype": "compact_boundary", "uuid": "b", "parentUuid": null, "logicalParentUuid": "a1",
            "compactMetadata": { "trigger": "auto", "preservedSegment": { "headUuid": "u1", "anchorUuid": "cs", "tailUuid": "a1" } } }),
        json!({ "type": "user", "uuid": "cs", "parentUuid": "b", "isCompactSummary": true, "message": { "role": "user", "content": "This session is being continued" } }),
        user("u2", Some("cs"), "16-е"),
        reply("a2", "u2", "ответ 16-го"),
    ];
    let text = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n") + "\n";
    let texts: Vec<String> = history_from_jsonl(&text, None)
        .iter()
        .filter_map(|i| match i {
            ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["13-е", "ответ 13-го", "14-е", "ответ 14-го", "16-е", "ответ 16-го"]);
}

#[test]
fn json_matches_shared_types() {
    let state = SessionState {
        id: "s".into(),
        sdk_session_id: None,
        project_id: "acme".into(),
        task_key: Some("42".into()),
        coordinator: false,
        title: "#42".into(),
        status: SessionStatus::Waiting,
        permission_mode: Some(PermissionModeName::AcceptEdits),
        model: None,
        cwd: "/w".into(),
        cost_usd: 0.5,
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
    };
    assert_eq!(
        serde_json::to_value(&state).unwrap(),
        json!({ "id": "s", "sdkSessionId": null, "projectId": "acme", "taskKey": "42", "coordinator": false, "title": "#42",
                "status": "waiting", "permissionMode": "acceptEdits", "model": null, "cwd": "/w", "costUsd": 0.5, "createdAt": "t",
                "mcp": [], "error": null })
    );
    let card = ChatItem::Permission {
        id: "p".into(),
        ts: "t".into(),
        tool_name: "Bash".into(),
        tool_use_id: None,
        input: json!({}),
        title: None,
        description: None,
        reason: None,
        can_remember: true,
        remember_label: Some(vec!["ls".into()]),
        default_to_no: false,
        questions: None,
        status: PermissionStatus::Pending,
        subagent: None,
    };
    assert_eq!(
        serde_json::to_value(&card).unwrap(),
        json!({ "kind": "permission", "id": "p", "ts": "t", "toolName": "Bash", "toolUseId": null, "input": {}, "title": null,
                "description": null, "reason": null, "canRemember": true, "rememberLabel": ["ls"], "defaultToNo": false,
                "questions": null, "status": "pending" })
    );
    let tool = ChatItem::Tool { id: "t".into(), ts: "t".into(), name: "Read".into(), input: Value::Null, status: ToolStatus::Denied, result: None, parent_id: None, end_ts: None, subagent: None };
    assert_eq!(serde_json::to_value(&tool).unwrap(), json!({ "kind": "tool", "id": "t", "ts": "t", "name": "Read", "input": null, "status": "denied", "result": null, "parentId": null }));
    let result = ChatItem::Result { id: "r".into(), ts: "t".into(), cost_usd: 0.0, duration_ms: 5, turns: 1, is_error: false, text: None, recover: None };
    assert_eq!(serde_json::to_value(&result).unwrap(), json!({ "kind": "result", "id": "r", "ts": "t", "costUsd": 0.0, "durationMs": 5, "turns": 1, "isError": false, "text": null }));
    let notice = ChatItem::Notice { id: "n".into(), ts: "t".into(), level: NoticeLevel::Error, text: "x".into() };
    let ev = SessionEvent::Item { item: notice };
    assert_eq!(serde_json::to_value(&ev).unwrap(), json!({ "type": "item", "item": { "kind": "notice", "id": "n", "ts": "t", "level": "error", "text": "x" } }));
    let snap = SessionEvent::Snapshot { state, items: vec![], older: 0 };
    assert_eq!(serde_json::to_value(&snap).unwrap()["type"], "snapshot");

    let a: PermissionAnswer = serde_json::from_value(json!({ "behavior": "allow", "remember": true, "answers": { "q": "a" }, "mode": "plan" })).unwrap();
    assert!(matches!(a, PermissionAnswer::Allow { remember: Some(true), mode: Some(PermissionModeName::Plan), answers: Some(_) }));
    let d: PermissionAnswer = serde_json::from_value(json!({ "behavior": "deny", "message": "нет" })).unwrap();
    assert_eq!(d, PermissionAnswer::Deny { message: Some("нет".into()) });
    // CreateSession по умолчанию — новая сессия без продолжения
    assert!(CreateSession::default().resume.is_none());
}
