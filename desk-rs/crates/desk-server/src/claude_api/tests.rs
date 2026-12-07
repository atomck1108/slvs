use super::*;
use serde_json::json;

#[test]
fn chat_item_json_matches_ts() {
    let item = ChatItem::User {
        id: "u1".into(),
        ts: "t".into(),
        text: "hi".into(),
        with_context: true,
        attachments: None,
        queued: None,
    };
    assert_eq!(
        serde_json::to_value(&item).unwrap(),
        json!({"kind":"user","id":"u1","ts":"t","text":"hi","withContext":true})
    );
    let ev = SessionEvent::Delta { id: "a".into(), text: "b".into() };
    assert_eq!(serde_json::to_value(&ev).unwrap(), json!({"type":"delta","id":"a","text":"b"}));
}

#[test]
fn permission_answer_parses() {
    let a: PermissionAnswer =
        serde_json::from_value(json!({"behavior":"allow","remember":true,"mode":"acceptEdits"})).unwrap();
    assert_eq!(
        a,
        PermissionAnswer::Allow { remember: Some(true), answers: None, mode: Some(PermissionMode::AcceptEdits) }
    );
    let d: PermissionAnswer = serde_json::from_value(json!({"behavior":"deny"})).unwrap();
    assert_eq!(d, PermissionAnswer::Deny { message: None });
}

#[test]
fn zero_counters_are_skipped_and_errors_map_to_status() {
    let ev = SessionEvent::Snapshot { state: sample_state(), items: vec![], older: 0 };
    let v = serde_json::to_value(&ev).unwrap();
    assert!(v.get("older").is_none());
    assert!(v["state"].get("compactions").is_none());
    let ev = SessionEvent::Snapshot { state: SessionState { compactions: 2, ..sample_state() }, items: vec![], older: 3 };
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!((v["older"].clone(), v["state"]["compactions"].clone()), (json!(3), json!(2)));

    assert_eq!(ClaudeError::SessionNotFound.status(), 500);
    assert_eq!(ClaudeError::Failed("x".into()).status(), 500);
    assert_eq!(ClaudeError::BadRequest("y".into()).to_string(), "y");
    assert_eq!(ClaudeError::BadRequest("y".into()).status(), 400);
    assert_eq!(ClaudeError::NotImplemented.status(), 501);
}

fn sample_state() -> SessionState {
    SessionState {
        id: "s".into(),
        sdk_session_id: None,
        project_id: "p".into(),
        task_key: None,
        coordinator: false,
        title: "t".into(),
        status: SessionStatus::Idle,
        permission_mode: None,
        model: None,
        cwd: "/".into(),
        cost_usd: 0.0,
        created_at: "now".into(),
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
