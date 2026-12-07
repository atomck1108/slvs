use super::*;

// ---------- тело запроса ----------

/// Поле `model` формы multipart (`--граница`, `Content-Disposition: form-data; name="model"`).
fn multipart_model(body: &[u8]) -> Option<String> {
    if !body.starts_with(b"--") {
        return None;
    }
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let head = find(body, b"name=\"model\"")?;
    let rest = &body[head..];
    let start = find(rest, b"\r\n\r\n")? + 4;
    let rest = &rest[start..];
    let end = find(rest, b"\r\n").unwrap_or(rest.len()).min(200);
    let model = std::str::from_utf8(&rest[..end]).ok()?.trim();
    (!model.is_empty()).then(|| model.to_string())
}

/// Что известно о запросе из его тела.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RequestInfo {
    pub model: Option<String>,
    pub stream: bool,
}

/// Разбирает тело запроса и, если это генерация (JSON-объект с `model`), добавляет
/// `bothub.includeUsage: true` (если клиент сам не задал `includeUsage`/`include_usage`) и
/// `stream_options.include_usage: true` для потоковых `chat/completions`. `None` — тело не
/// менялось и уходит как есть.
pub fn prepare_body(body: &[u8], endpoint: &str, cfg: &BothubConfig) -> (Option<Vec<u8>>, RequestInfo) {
    let Ok(Value::Object(mut obj)) = serde_json::from_slice::<Value>(body) else {
        // Правка картинки (`images/edits`) — multipart: тело не меняется, модель — из поля `model`.
        return (None, RequestInfo { model: multipart_model(body), stream: false });
    };
    let info = RequestInfo {
        model: obj.get("model").and_then(Value::as_str).map(String::from),
        stream: obj.get("stream").and_then(Value::as_bool).unwrap_or(false),
    };
    if info.model.is_none() {
        return (None, info);
    }
    let mut changed = false;
    if cfg.include_usage {
        match obj.get_mut("bothub") {
            None => {
                obj.insert("bothub".into(), json!({ "includeUsage": true }));
                changed = true;
            }
            Some(Value::Object(b)) if !b.contains_key("includeUsage") && !b.contains_key("include_usage") => {
                b.insert("includeUsage".into(), Value::Bool(true));
                changed = true;
            }
            _ => {}
        }
    }
    if cfg.stream_usage && info.stream && endpoint.trim_end_matches('/').ends_with("chat/completions") {
        match obj.get_mut("stream_options") {
            None => {
                obj.insert("stream_options".into(), json!({ "include_usage": true }));
                changed = true;
            }
            Some(Value::Object(o)) if !o.contains_key("include_usage") => {
                o.insert("include_usage".into(), Value::Bool(true));
                changed = true;
            }
            _ => {}
        }
    }
    if !changed {
        return (None, info);
    }
    (serde_json::to_vec(&Value::Object(obj)).ok(), info)
}

// ---------- к какой сессии относится ----------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Attribution {
    pub session: Option<String>,
    pub sdk_session: Option<String>,
    pub project: Option<String>,
    pub how: &'static str,
}

/// Сессия запроса. `header_sdk` — `X-Claude-Code-Session-Id` (если CLIProxy его передал),
/// `stored_project` — проект сохранённой сессии с этим id.
pub fn attribute(header_sdk: Option<&str>, sessions: &[SessionState], stored_project: Option<String>, cfg: &BothubConfig) -> Attribution {
    if let Some(h) = header_sdk.map(str::trim).filter(|h| !h.is_empty()) {
        if let Some(s) = sessions.iter().find(|s| s.sdk_session_id.as_deref() == Some(h)) {
            return Attribution { session: Some(s.id.clone()), sdk_session: Some(h.into()), project: Some(s.project_id.clone()), how: "header" };
        }
        return Attribution { session: None, sdk_session: Some(h.into()), project: stored_project, how: "header" };
    }
    let running: Vec<&SessionState> = sessions.iter().filter(|s| s.status == SessionStatus::Running).collect();
    let bothub: Vec<&SessionState> = running.iter().copied().filter(|s| cfg.is_bothub_model(s.model.as_deref())).collect();
    if let [s] = bothub.as_slice() {
        return Attribution { session: Some(s.id.clone()), sdk_session: s.sdk_session_id.clone(), project: Some(s.project_id.clone()), how: "single" };
    }
    let pool = if bothub.is_empty() { &running } else { &bothub };
    if let Some(first) = pool.first() {
        if pool.iter().all(|s| s.project_id == first.project_id) {
            return Attribution { project: Some(first.project_id.clone()), how: "project", ..Default::default() };
        }
    }
    Attribution { how: "none", ..Default::default() }
}
