//! Протокол `claude --input-format stream-json --output-format stream-json`, как его ведёт
//! `@anthropic-ai/claude-agent-sdk` (0.3.302): построчный JSON в обе стороны плюс управляющие
//! запросы `control_request` / `control_response` / `control_cancel_request`.
//!
//! Типы держат только поля, которые нужны панели; всё остальное лежит в `extra` (или целиком в
//! `Value`), так что новые поля CLI разбор не ломают, а неизвестные типы сообщений попадают в `Other`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::types::PermissionModeName;

/// Строка stdout CLI.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CliMessage {
    System(SystemMessage),
    Assistant(AssistantMessage),
    User(UserMessage),
    Result(ResultMessage),
    StreamEvent(StreamEventMessage),
    ControlRequest(ControlRequestEnvelope),
    ControlResponse(ControlResponseEnvelope),
    ControlCancelRequest(ControlCancelRequest),
    /// keep_alive, rate_limit_event, active_goal, autocompact_state и всё, что появится потом.
    #[serde(other)]
    Other,
}

impl CliMessage {
    pub fn parse(line: &str) -> serde_json::Result<CliMessage> {
        serde_json::from_str(line)
    }

    /// Из уже разобранной строки (дерево переезжает в сообщение без копий строк).
    pub fn from_value(value: Value) -> serde_json::Result<CliMessage> {
        serde_json::from_value(value)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct McpServerStatus {
    pub name: String,
    pub status: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `type: "system"`: init, status, compact_boundary, api_retry, permission_denied, session_state_changed …
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SystemMessage {
    pub subtype: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub uuid: Option<String>,
    // init
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, rename = "permissionMode")]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub mcp_servers: Option<Vec<McpServerStatus>>,
    #[serde(default)]
    pub cwd: Option<String>,
    // status: «requesting», «compacting» или null
    #[serde(default)]
    pub status: Option<Value>,
    // api_retry
    #[serde(default)]
    pub attempt: Option<u64>,
    #[serde(default)]
    pub max_retries: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
    // permission_denied
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub decision_reason: Option<String>,
    // session_state_changed
    #[serde(default)]
    pub state: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SystemMessage {
    pub fn mode(&self) -> Option<PermissionModeName> {
        self.permission_mode.as_deref().and_then(|m| m.parse().ok())
    }

    pub fn status_str(&self) -> Option<&str> {
        self.status.as_ref().and_then(Value::as_str)
    }
}

/// Сообщение API (`BetaMessage` / `MessageParam`): нужен только `content`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct ApiMessage {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub content: Value,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AssistantMessage {
    #[serde(default)]
    pub message: ApiMessage,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    /// `SDKAssistantMessageError`: authentication_failed, rate_limit, overloaded …
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub uuid: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UserMessage {
    #[serde(default)]
    pub message: ApiMessage,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    #[serde(default, rename = "isReplay")]
    pub is_replay: Option<bool>,
    #[serde(default)]
    pub uuid: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ResultMessage {
    pub subtype: String,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default)]
    pub duration_ms: f64,
    #[serde(default)]
    pub num_turns: u64,
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    #[serde(default)]
    pub result: Option<String>,
    /// У ошибочных subtype — список строк.
    #[serde(default)]
    pub errors: Vec<Value>,
    #[serde(default)]
    pub uuid: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl ResultMessage {
    pub fn error_text(&self) -> String {
        self.errors
            .iter()
            .map(|e| match e {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StreamEventMessage {
    /// `BetaRawMessageStreamEvent`: message_start, content_block_start, content_block_delta …
    pub event: Value,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Запрос от CLI к хосту (can_use_tool, hook_callback, …). `request` разбирается по `subtype`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ControlRequestEnvelope {
    pub request_id: String,
    pub request: Value,
}

impl ControlRequestEnvelope {
    pub fn subtype(&self) -> &str {
        self.request.get("subtype").and_then(Value::as_str).unwrap_or("")
    }

    pub fn typed(&self) -> serde_json::Result<IncomingRequest> {
        serde_json::from_value(self.request.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "subtype", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum IncomingRequest {
    CanUseTool(CanUseToolRequest),
    HookCallback(HookCallbackRequest),
    #[serde(other)]
    Other,
}

/// `SDKControlPermissionRequest`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CanUseToolRequest {
    pub tool_name: String,
    #[serde(default)]
    pub input: Map<String, Value>,
    #[serde(default)]
    pub permission_suggestions: Option<Vec<Value>>,
    #[serde(default)]
    pub blocked_path: Option<String>,
    #[serde(default)]
    pub decision_reason: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_to_no: Option<bool>,
    #[serde(default)]
    pub suppress_always_allow_rule: Option<bool>,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `SDKHookCallbackRequest`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HookCallbackRequest {
    pub callback_id: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub tool_use_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ControlResponseEnvelope {
    pub response: ControlResponseBody,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ControlResponseBody {
    pub subtype: String,
    pub request_id: String,
    #[serde(default)]
    pub response: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ControlCancelRequest {
    pub request_id: String,
}

// ---------- от хоста к CLI ----------

/// `SDKControlInitializeRequest` (только то, что использует панель).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_system_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// `{ matcher, hookCallbackIds, timeout? }` для `initialize.hooks[event]`.
pub fn hook_matcher(matcher: &str, callback_ids: &[&str]) -> Value {
    serde_json::json!({ "matcher": matcher, "hookCallbackIds": callback_ids })
}

pub fn control_request(request_id: &str, request: Value) -> Value {
    serde_json::json!({ "type": "control_request", "request_id": request_id, "request": request })
}

pub fn control_success(request_id: &str, response: Value) -> Value {
    serde_json::json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request_id, "response": response }
    })
}

pub fn control_error(request_id: &str, error: &str) -> Value {
    serde_json::json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": request_id, "error": error }
    })
}

/// Сообщение пользователя (`SDKUserMessage`). `content` — строка или блоки (text + image).
pub fn user_message(content: Value) -> Value {
    serde_json::json!({
        "type": "user",
        "session_id": "",
        "message": { "role": "user", "content": content },
        "parent_tool_use_id": null
    })
}

/// Ответ на `can_use_tool` (`PermissionResult`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "behavior", rename_all = "lowercase")]
pub enum PermissionResult {
    Allow {
        #[serde(rename = "updatedInput")]
        updated_input: Map<String, Value>,
        #[serde(rename = "updatedPermissions", skip_serializing_if = "Option::is_none")]
        updated_permissions: Option<Vec<Value>>,
        #[serde(rename = "toolUseID", skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
    Deny {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        interrupt: Option<bool>,
        #[serde(rename = "toolUseID", skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
    },
}

impl PermissionResult {
    pub fn deny(message: impl Into<String>) -> Self {
        PermissionResult::Deny { message: message.into(), interrupt: None, tool_use_id: None }
    }

    pub fn allow(input: Map<String, Value>) -> Self {
        PermissionResult::Allow { updated_input: input, updated_permissions: None, tool_use_id: None }
    }

    pub fn with_tool_use_id(mut self, id: Option<String>) -> Self {
        match &mut self {
            PermissionResult::Allow { tool_use_id, .. } | PermissionResult::Deny { tool_use_id, .. } => *tool_use_id = id,
        }
        self
    }
}

/// Ответ хука PreToolUse с отказом.
pub fn pre_tool_use_deny(reason: &str) -> Value {
    serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason
        }
    })
}
