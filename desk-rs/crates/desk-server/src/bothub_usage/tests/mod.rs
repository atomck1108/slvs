use super::*;
use crate::claude_api::*;
use async_trait::async_trait;
use axum::routing::post;
use axum::Router;
use std::sync::atomic::{AtomicUsize, Ordering};

fn cfg() -> BothubConfig {
    BothubConfig::default()
}

/// Пример ответа из документации BotHub (Chat Completions).
const DOC_RESPONSE: &str = r#"{"id":"gen-1779989130-XaEliNRQ9QbSu4dyJgr3","object":"chat.completion","created":1779989130,"model":"anthropic/claude-4.7-opus-fast-20260512","provider":"Anthropic","system_fingerprint":null,"service_tier":"default","choices":[{"index":0,"logprobs":null,"finish_reason":"stop","native_finish_reason":"end_turn","message":{"role":"assistant","content":"ИИ-помощник от Anthropic.","refusal":null,"reasoning":null}}],"usage":{"prompt_tokens":29,"completion_tokens":19,"total_tokens":48,"cost":0.00372,"is_byok":false,"prompt_tokens_details":{"cached_tokens":5,"cache_write_tokens":2,"audio_tokens":0,"video_tokens":0},"cost_details":{"upstream_inference_cost":0.00372,"upstream_inference_prompt_cost":0.00087,"upstream_inference_completions_cost":0.00285},"completion_tokens_details":{"reasoning_tokens":3,"image_tokens":0,"audio_tokens":0},"speed":"fast","bothub":{"caps":1234.5}}}"#;

fn session(id: &str, project: &str, status: SessionStatus, model: Option<&str>) -> SessionState {
    SessionState {
        id: id.into(),
        sdk_session_id: Some(format!("sdk-{id}")),
        project_id: project.into(),
        task_key: None,
        coordinator: false,
        title: id.into(),
        status,
        permission_mode: None,
        model: model.map(String::from),
        cwd: "/".into(),
        cost_usd: 0.0,
        created_at: "2026-11-11T00:00:00.000Z".into(),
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

mod unit;
mod relay;
