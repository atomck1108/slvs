//! Чистый разбор событий stream-json CLI и текстов ошибок: без состояния сессии и ввода-вывода.

use serde_json::Value;

use crate::protocol::{AssistantMessage, CliMessage, ResultMessage, SystemMessage};
use crate::types::RetryInfo;

/// Ошибка про картинки от провайдера, который их не принимает.
pub fn rejects_images(text: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)(image|vision|multimodal|multi-modal|picture|картинк|изображен)[^\n]{0,80}(not|unsupported|support|invalid|reject|allowed|не поддерж)|(not|un)\s*support(ed)?[^\n]{0,40}(image|vision)").unwrap()
    })
    .is_match(text)
}

/// Строка stderr похожа на ошибку запроса.
pub(super) fn stderr_error(line: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)\b(error|failed|refused|timed? ?out|ECONNRESET|ECONNREFUSED|socket hang up|fetch failed)\b").unwrap()).is_match(line)
}

/// Модель сессии после ответа, где провайдер назвал модель `reported`: `(model, reported_model)`.
/// Выбранная модель с префиксом маршрута CLIProxy (`bothub/claude-…`, `cursor/…`) остаётся как есть:
/// по ней идут `set_model`, продолжение, остановка Claude и расход BotHub/Cursor, а BotHub
/// отвечает своим id (`anthropic/claude-…`) — он уходит только в `reported_model` для подсказки.
/// Без префикса (алиас `opus`, «авто» CLIProxy, по умолчанию) берётся модель из ответа, как раньше.
pub fn reported_model(chosen: Option<&str>, reported: &str) -> (Option<String>, Option<String>) {
    match chosen {
        Some(c) if c.contains('/') => (Some(c.to_string()), (!c.eq_ignore_ascii_case(reported)).then(|| reported.to_string())),
        _ => (Some(reported.to_string()), None),
    }
}
/// Понятный текст ошибки CLI; `label` — маршрут модели («Claude», «BotHub», «Cursor»).
pub(super) fn error_text(code: &str, label: &str) -> Option<String> {
    Some(match code {
        "authentication_failed" => "Claude Code не авторизован. Войдите в Claude Code (/login) и откройте сессию заново.".into(),
        "billing_error" => format!("Проблема с оплатой: {label}."),
        "rate_limit" => format!("Упёрлись в лимит запросов {label}. Подождите и повторите."),
        "overloaded" => format!("Серверы {label} перегружены, запрос повторится."),
        _ => return None,
    })
}

/// Полоса ошибки ответа: понятный текст по коду CLI; «запрос слишком большой для <провайдер>»;
/// код `unknown` (или пустой) не показывается — вместо него текст ошибки API, если он есть.
pub fn assistant_error(code: &str, label: &str, model: Option<&str>, api: Option<&str>) -> String {
    let api = api.map(str::trim).filter(|t| !t.is_empty());
    if let Some(t) = api.filter(|t| crate::oversize::too_large(t, None)) {
        let provider = crate::oversize::provider_of(t, model);
        return format!(
            "{}: {} — разговор начнётся заново с передачей дел.",
            crate::failover::upper_first(&crate::oversize::reason(provider)),
            crate::session_log::clip(t, 300)
        );
    }
    if let Some(text) = error_text(code, label) {
        return text;
    }
    let code = code.trim();
    match api {
        Some(t) => format!("Ошибка {label}: {}", crate::session_log::clip(t, 400)),
        None if code.is_empty() || code.eq_ignore_ascii_case("unknown") => format!("Ошибка {label} без подробностей — CLI не передал текст ошибки (журнал сессии)."),
        None => format!("Ошибка {label}: {code}"),
    }
}

/// Метка события для журнала хода (`note_event`); `None` — событие не отмечается.
pub(super) fn event_label(m: &CliMessage) -> Option<String> {
    match m {
        CliMessage::System(s) if matches!(s.subtype.as_str(), "init" | "status" | "session_state_changed") => None,
        CliMessage::System(s) => Some(format!("system:{}", s.subtype)),
        CliMessage::StreamEvent(e) => {
            let kind = e.event.get("type").and_then(Value::as_str).unwrap_or("");
            let sub = e.event.pointer("/delta/type").or_else(|| e.event.pointer("/content_block/type")).and_then(Value::as_str);
            Some(match sub {
                Some(sub) => format!("{kind}:{sub}"),
                None => kind.to_string(),
            })
        }
        CliMessage::Assistant(_) => Some("assistant".into()),
        CliMessage::User(_) => Some("tool_result".into()),
        CliMessage::Result(_) => Some("result".into()),
        _ => None,
    }
}

/// Что панели нужно из сообщения `assistant`, кроме ленты.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AssistantView<'a> {
    /// Модель ответа, как её назвал CLI (`<synthetic>` — служебное сообщение CLI).
    pub model: Option<&'a str>,
    /// Текстовые блоки через перевод строки.
    pub text: String,
    pub synthetic: bool,
    /// Ошибку API CLI присылает текстом от «<synthetic>»: «API Error: Stream idle timeout …».
    pub api_error: Option<String>,
}

impl AssistantView<'_> {
    /// Модель, которая на самом деле ответила (не пустая и не служебная `<…>`).
    pub fn answered_by(&self) -> Option<&str> {
        self.model.filter(|m| !m.is_empty() && !m.starts_with('<'))
    }
}

pub(super) fn assistant_view(a: &AssistantMessage) -> AssistantView<'_> {
    let model = a.message.extra.get("model").and_then(Value::as_str);
    let text = a.message.content.as_array().into_iter().flatten().filter_map(|b| b.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n");
    let synthetic = model == Some("<synthetic>");
    let api_error = (synthetic && text.starts_with("API Error")).then(|| text.clone());
    AssistantView { model, text, synthetic, api_error }
}

/// Блок ответа, который видит защита от петли.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum LoopBlock<'a> {
    ToolUse { name: &'a str, input: &'a Value },
    Text(&'a str),
}

pub(super) fn loop_blocks(content: &Value) -> Vec<LoopBlock<'_>> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match block.get("type").and_then(Value::as_str) {
            Some("tool_use") => Some(LoopBlock::ToolUse {
                name: block.get("name").and_then(Value::as_str).unwrap_or(""),
                input: block.get("input").unwrap_or(&Value::Null),
            }),
            Some("text") => Some(LoopBlock::Text(block.get("text").and_then(Value::as_str).unwrap_or(""))),
            _ => None,
        })
        .collect()
}

/// Стоимость хода по накопительному `total_cost_usd` CLI: `(стоимость хода, новый итог)`.
/// Итог меньше прошлого (новый процесс, `/clear`) — весь итог считается этим ходом.
pub(super) fn turn_cost(total: Option<f64>, last_total: f64) -> (f64, f64) {
    let total = total.unwrap_or(0.0);
    (if total >= last_total { total - last_total } else { total }, total)
}

/// Итог `result` для ленты.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct ResultOutcome {
    /// Сырой текст ошибки (пусто у `success`): по нему ищутся исчерпание, смена модели, картинки.
    pub error: String,
    /// Понятный текст служебного кода CLI (`crate::turn_error::explain`), если он распознан.
    pub explained: Option<String>,
    /// `continue` — показать «Продолжить».
    pub recover: Option<String>,
    /// Текст итога в ленте.
    pub text: Option<String>,
}

/// Текст итога хода: служебный код CLI — понятным текстом; ошибка без текста — ошибка API хода
/// (`turn_error`) или `result`, а нет и их — заглушка про журнал.
pub(super) fn result_outcome(r: &ResultMessage, turn_error: Option<&str>, model: Option<&str>) -> ResultOutcome {
    let raw = if r.subtype == "success" {
        None
    } else {
        let t = r.error_text();
        Some(if t.is_empty() { r.subtype.clone() } else { t })
    };
    let error = raw.clone().unwrap_or_default();
    let explained = raw.as_deref().and_then(|t| crate::turn_error::explain(&r.subtype, if t == r.subtype { "" } else { t }));
    let recover = explained.as_ref().and_then(|e| e.recover).map(String::from);
    let explained = explained.map(|e| e.text);
    let mut text = explained.clone().or(raw);
    if r.is_error && text.as_deref().is_none_or(|t| t.trim().is_empty() || t == "success") {
        let api = turn_error.map(str::to_string).or_else(|| r.result.clone().filter(|t| !t.trim().is_empty()));
        text = Some(match api {
            Some(t) if crate::oversize::too_large(&t, None) => {
                crate::failover::upper_first(&crate::oversize::reason(crate::oversize::provider_of(&t, model)))
            }
            Some(t) => crate::session_log::clip(&t, 400).to_string(),
            None => "ход закончился ошибкой без текста (подробности — в журнале сессии)".into(),
        });
    }
    ResultOutcome { error, explained, recover, text }
}

/// Ошибка `system/api_retry`: `(код, код и текст ошибки, HTTP-статус)`.
pub(super) fn retry_error(m: &SystemMessage) -> (String, String, Option<i64>) {
    let err = m.error.clone().unwrap_or_default();
    let message = m.extra.get("error_message").or_else(|| m.extra.get("message")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
    let full = format!("{err} {}", message.unwrap_or_default());
    (err, full, m.extra.get("error_status").and_then(Value::as_i64))
}

/// Полоса повтора хода из `system/api_retry`; `why` — текст ошибки для владельца.
pub(super) fn retry_info(m: &SystemMessage, why: String, at: String) -> RetryInfo {
    RetryInfo {
        attempt: m.attempt.unwrap_or(0),
        max_retries: m.max_retries.unwrap_or(0),
        error: why,
        status: m.extra.get("error_status").and_then(Value::as_i64),
        delay_ms: m.extra.get("retry_delay_ms").and_then(Value::as_u64),
        waited_ms: m.extra.get("no_response").and_then(|n| n.get("waited_ms")).and_then(Value::as_u64),
        at,
    }
}

/// Строка журнала о повторе.
pub(super) fn retry_log(r: &RetryInfo) -> String {
    let opt = |v: Option<String>| v.unwrap_or_else(|| "—".into());
    format!(
        "повтор {}/{}: {} (статус {}, пауза {} мс, ждал заголовков {} мс)",
        r.attempt,
        r.max_retries,
        r.error,
        opt(r.status.map(|s| s.to_string())),
        opt(r.delay_ms.map(|s| s.to_string())),
        opt(r.waited_ms.map(|s| s.to_string()))
    )
}

/// `system/task_started`: `(id задачи субагента, ушёл ли он в фон)`.
pub(super) fn task_started(m: &SystemMessage) -> (Option<String>, bool) {
    let task_id = m.extra.get("task_id").and_then(Value::as_str).map(str::to_string);
    (task_id, m.extra.get("is_backgrounded").and_then(Value::as_bool) == Some(true))
}

/// `system/task_notification`: `(успешно, итог)`; итог — ответ субагента или краткая сводка CLI.
pub(super) fn task_finished(m: &SystemMessage) -> (bool, Option<String>) {
    let ok = m.status_str() == Some("completed");
    let result = m.extra.get("result").and_then(|r| r.get("content")).map(crate::transcript::tool_result_text).filter(|t| !t.trim().is_empty());
    let summary = m.extra.get("summary").and_then(Value::as_str).map(str::to_string);
    (ok, result.or(summary))
}

/// Почему CLI отказал в вызове (`system/permission_denied`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DenyCause {
    /// Сбой классификатора авто-режима.
    Outage,
    /// Проверка безопасности CLI (`decision_reason_type: "safetyCheck"`).
    SafetyCheck,
    Other,
}

pub(super) fn deny_cause(m: &SystemMessage) -> DenyCause {
    let message = m.message.as_deref().unwrap_or_default();
    if crate::classifier::is_outage(message) || m.decision_reason.as_deref().is_some_and(crate::classifier::is_outage) {
        DenyCause::Outage
    } else if m.extra.get("decision_reason_type").and_then(Value::as_str) == Some("safetyCheck") {
        DenyCause::SafetyCheck
    } else {
        DenyCause::Other
    }
}

/// Шаг потока ответа (`stream_event` верхнего уровня).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StreamStep {
    /// Новое сообщение модели: id (нет — придумать).
    MessageStart(Option<String>),
    /// Начат текстовый блок `index`.
    TextStart(u64),
    /// Начат вызов инструмента.
    ToolStart { id: String, name: String },
    /// Кусок блока `index`: `token` — модель пишет текст или рассуждает; `text` — только у текстового.
    Delta { index: u64, token: bool, text: Option<String> },
    Other,
}

pub(super) fn stream_step(event: &Value) -> StreamStep {
    let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
    match event.get("type").and_then(Value::as_str).unwrap_or("") {
        "message_start" => StreamStep::MessageStart(event.pointer("/message/id").and_then(Value::as_str).map(str::to_string)),
        "content_block_start" => {
            let block = event.get("content_block").unwrap_or(&Value::Null);
            match block.get("type").and_then(Value::as_str) {
                Some("text") => StreamStep::TextStart(index),
                Some("tool_use") => {
                    let str_of = |k: &str| match block.get(k) {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => String::new(),
                    };
                    // Без id предпросмотр не к чему привязать: сообщение модели его не заменит, а второй
                    // такой вызов затёр бы первый. Инструмент придёт целиком в `assistant`.
                    let id = str_of("id");
                    if id.is_empty() {
                        return StreamStep::Other;
                    }
                    StreamStep::ToolStart { id, name: str_of("name") }
                }
                _ => StreamStep::Other,
            }
        }
        "content_block_delta" => {
            let Some(delta) = event.get("delta") else { return StreamStep::Other };
            let kind = delta.get("type").and_then(Value::as_str);
            let text = (kind == Some("text_delta")).then(|| match delta.get("text") {
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            });
            StreamStep::Delta { index, token: matches!(kind, Some("text_delta" | "thinking_delta")), text }
        }
        _ => StreamStep::Other,
    }
}

#[cfg(test)]
mod reported_model_tests {
    use super::reported_model;

    #[test]
    fn routed_model_is_kept() {
        let (m, r) = reported_model(Some("bothub/claude-sonnet-4-5"), "anthropic/claude-sonnet-4.5");
        assert_eq!(m.as_deref(), Some("bothub/claude-sonnet-4-5"));
        assert_eq!(r.as_deref(), Some("anthropic/claude-sonnet-4.5"));
        assert_eq!(reported_model(Some("cursor/claude-4.5-sonnet"), "cursor/claude-4.5-sonnet"), (Some("cursor/claude-4.5-sonnet".into()), None));
        // Алиас и модель по умолчанию — как раньше, модель из ответа.
        assert_eq!(reported_model(Some("opus"), "claude-opus-4-5"), (Some("claude-opus-4-5".into()), None));
        assert_eq!(reported_model(None, "claude-sonnet-4-5"), (Some("claude-sonnet-4-5".into()), None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cli(v: Value) -> CliMessage {
        serde_json::from_value(v).unwrap()
    }

    fn system(v: Value) -> SystemMessage {
        match cli(v) {
            CliMessage::System(s) => s,
            other => panic!("не system: {other:?}"),
        }
    }

    fn result(v: Value) -> ResultMessage {
        match cli(v) {
            CliMessage::Result(r) => r,
            other => panic!("не result: {other:?}"),
        }
    }

    fn assistant(v: Value) -> AssistantMessage {
        match cli(v) {
            CliMessage::Assistant(a) => a,
            other => panic!("не assistant: {other:?}"),
        }
    }

    #[test]
    fn event_labels() {
        let label = |v: Value| event_label(&cli(v));
        assert_eq!(label(json!({"type": "system", "subtype": "init"})), None);
        assert_eq!(label(json!({"type": "system", "subtype": "status"})), None);
        assert_eq!(label(json!({"type": "system", "subtype": "api_retry"})).as_deref(), Some("system:api_retry"));
        assert_eq!(
            label(json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta"}}})).as_deref(),
            Some("content_block_delta:text_delta")
        );
        assert_eq!(
            label(json!({"type": "stream_event", "event": {"type": "content_block_start", "content_block": {"type": "tool_use"}}})).as_deref(),
            Some("content_block_start:tool_use")
        );
        assert_eq!(label(json!({"type": "stream_event", "event": {"type": "message_stop"}})).as_deref(), Some("message_stop"));
        assert_eq!(label(json!({"type": "assistant", "message": {"content": []}})).as_deref(), Some("assistant"));
        assert_eq!(label(json!({"type": "user", "message": {"content": []}})).as_deref(), Some("tool_result"));
        assert_eq!(label(json!({"type": "result", "subtype": "success"})).as_deref(), Some("result"));
        assert_eq!(label(json!({"type": "keep_alive"})), None);
    }

    #[test]
    fn assistant_view_text_model_and_api_error() {
        let a = assistant(json!({"type": "assistant", "message": {"model": "claude-opus-4-5", "content": [
            {"type": "text", "text": "раз"}, {"type": "tool_use", "id": "t1", "name": "Bash", "input": {}}, {"type": "text", "text": "два"}
        ]}}));
        let v = assistant_view(&a);
        assert_eq!(v.text, "раз\nдва");
        assert_eq!(v.answered_by(), Some("claude-opus-4-5"));
        assert!(!v.synthetic);
        assert_eq!(v.api_error, None);

        let a = assistant(json!({"type": "assistant", "message": {"model": "<synthetic>", "content": [
            {"type": "text", "text": "API Error: Stream idle timeout"}
        ]}}));
        let v = assistant_view(&a);
        assert!(v.synthetic);
        assert_eq!(v.answered_by(), None);
        assert_eq!(v.api_error.as_deref(), Some("API Error: Stream idle timeout"));

        // Служебное сообщение без ошибки API и ответ без модели.
        let a = assistant(json!({"type": "assistant", "message": {"model": "<synthetic>", "content": [{"type": "text", "text": "No response"}]}}));
        assert_eq!(assistant_view(&a).api_error, None);
        let a = assistant(json!({"type": "assistant", "message": {"model": "", "content": "строка"}}));
        let v = assistant_view(&a);
        assert_eq!((v.answered_by(), v.text.as_str()), (None, ""));
    }

    #[test]
    fn loop_blocks_take_tool_calls_and_text() {
        let content = json!([
            {"type": "text", "text": "думаю"},
            {"type": "tool_use", "name": "Bash", "input": {"command": "ls"}},
            {"type": "tool_use"},
            {"type": "thinking", "thinking": "…"}
        ]);
        let input = json!({"command": "ls"});
        assert_eq!(
            loop_blocks(&content),
            vec![
                LoopBlock::Text("думаю"),
                LoopBlock::ToolUse { name: "Bash", input: &input },
                LoopBlock::ToolUse { name: "", input: &Value::Null },
            ]
        );
        assert!(loop_blocks(&json!("текст строкой")).is_empty());
    }

    #[test]
    fn turn_cost_from_running_total() {
        assert_eq!(turn_cost(Some(1.5), 1.0), (0.5, 1.5));
        // Итог сбросился (новый процесс) — весь итог этим ходом.
        assert_eq!(turn_cost(Some(0.25), 1.0), (0.25, 0.25));
        assert_eq!(turn_cost(None, 0.0), (0.0, 0.0));
    }

    #[test]
    fn result_outcome_success_and_errors() {
        let ok = result_outcome(&result(json!({"type": "result", "subtype": "success", "result": "готово"})), None, None);
        assert_eq!(ok, ResultOutcome::default());

        // Ошибочный subtype: текст — из `errors`, а без них — сам subtype.
        let r = result(json!({"type": "result", "subtype": "error_max_turns", "is_error": true, "errors": ["слишком много шагов", {"code": 1}]}));
        let o = result_outcome(&r, None, None);
        assert_eq!(o.error, "слишком много шагов\n{\"code\":1}");
        assert_eq!(o.text.as_deref(), Some(o.error.as_str()));
        assert_eq!((o.explained, o.recover), (None, None));
        let o = result_outcome(&result(json!({"type": "result", "subtype": "error_custom", "is_error": true})), None, None);
        assert_eq!(o.error, "error_custom");
        assert_eq!(o.text.as_deref(), Some("error_custom"));
    }

    #[test]
    fn result_outcome_explains_diagnostic_code() {
        let raw = "[ede_diagnostic] result_type=user stop_reason=tool_use";
        let r = result(json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "errors": [raw]}));
        let o = result_outcome(&r, None, None);
        assert_eq!(o.error, raw);
        assert_eq!(o.recover.as_deref(), Some("continue"));
        assert!(o.explained.is_some());
        assert_eq!(o.text, o.explained);
    }

    #[test]
    fn result_outcome_error_without_text() {
        // `success` с флагом ошибки: текст — ошибка API хода, иначе `result`, иначе заглушка.
        let r = result(json!({"type": "result", "subtype": "success", "is_error": true, "result": "  "}));
        assert_eq!(result_outcome(&r, Some("API Error: 529 overloaded"), None).text.as_deref(), Some("API Error: 529 overloaded"));
        assert!(result_outcome(&r, None, None).text.unwrap().starts_with("ход закончился ошибкой без текста"));
        let r = result(json!({"type": "result", "subtype": "success", "is_error": true, "result": "Prompt is too long"}));
        let text = result_outcome(&r, None, Some("bothub/gpt-5")).text.unwrap();
        assert_ne!(text, "Prompt is too long", "слишком большой запрос — понятным текстом");
        assert!(text.chars().next().is_some_and(char::is_uppercase), "{text}");
    }

    #[test]
    fn api_retry_fields() {
        let m = system(json!({
            "type": "system", "subtype": "api_retry", "attempt": 2, "max_retries": 10, "error": "rate_limit",
            "error_status": 429, "error_message": "too many requests", "retry_delay_ms": 1500, "no_response": {"waited_ms": 30000}
        }));
        let (err, full, status) = retry_error(&m);
        assert_eq!((err.as_str(), full.as_str(), status), ("rate_limit", "rate_limit too many requests", Some(429)));
        let r = retry_info(&m, "лимит".into(), "2026-01-01T00:00:00Z".into());
        assert_eq!((r.attempt, r.max_retries, r.status, r.delay_ms, r.waited_ms), (2, 10, Some(429), Some(1500), Some(30000)));
        assert_eq!(r.error, "лимит");
        assert_eq!(retry_log(&r), "повтор 2/10: лимит (статус 429, пауза 1500 мс, ждал заголовков 30000 мс)");

        // Текст ошибки не строкой — как JSON; пустые поля — прочерк.
        let m = system(json!({"type": "system", "subtype": "api_retry", "error_message": {"x": 1}}));
        let (err, full, status) = retry_error(&m);
        assert_eq!((err.as_str(), full.as_str(), status), ("", " {\"x\":1}", None));
        let r = retry_info(&m, String::new(), String::new());
        assert_eq!(retry_log(&r), "повтор 0/0:  (статус —, пауза — мс, ждал заголовков — мс)");
    }

    #[test]
    fn subagent_task_events() {
        let m = system(json!({"type": "system", "subtype": "task_started", "tool_use_id": "t1", "task_id": "a1", "is_backgrounded": true}));
        assert_eq!(task_started(&m), (Some("a1".into()), true));
        let m = system(json!({"type": "system", "subtype": "task_started", "tool_use_id": "t1"}));
        assert_eq!(task_started(&m), (None, false));

        let m = system(json!({"type": "system", "subtype": "task_notification", "status": "completed",
            "result": {"content": [{"type": "text", "text": "сделано"}]}, "summary": "сводка"}));
        assert_eq!(task_finished(&m), (true, Some("сделано".into())));
        let m = system(json!({"type": "system", "subtype": "task_notification", "status": "failed", "result": {"content": "  "}, "summary": "сводка"}));
        assert_eq!(task_finished(&m), (false, Some("сводка".into())));
    }

    #[test]
    fn permission_denied_cause() {
        let m = system(json!({"type": "system", "subtype": "permission_denied", "message": "Auto mode classifier temporarily unavailable"}));
        assert_eq!(deny_cause(&m), DenyCause::Outage);
        let m = system(json!({"type": "system", "subtype": "permission_denied", "message": "нет", "decision_reason": "the classifier was unavailable"}));
        assert_eq!(deny_cause(&m), DenyCause::Outage);
        let m = system(json!({"type": "system", "subtype": "permission_denied", "message": "нет", "decision_reason_type": "safetyCheck"}));
        assert_eq!(deny_cause(&m), DenyCause::SafetyCheck);
        let m = system(json!({"type": "system", "subtype": "permission_denied", "message": "нет"}));
        assert_eq!(deny_cause(&m), DenyCause::Other);
    }

    #[test]
    fn stream_steps() {
        assert_eq!(stream_step(&json!({"type": "message_start", "message": {"id": "m1"}})), StreamStep::MessageStart(Some("m1".into())));
        assert_eq!(stream_step(&json!({"type": "message_start"})), StreamStep::MessageStart(None));
        assert_eq!(stream_step(&json!({"type": "content_block_start", "index": 2, "content_block": {"type": "text"}})), StreamStep::TextStart(2));
        assert_eq!(
            stream_step(&json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "t1", "name": 7}})),
            StreamStep::ToolStart { id: "t1".into(), name: "7".into() }
        );
        // Вызов без id — без предпросмотра (иначе «вечный» элемент с пустым id).
        assert_eq!(stream_step(&json!({"type": "content_block_start", "content_block": {"type": "tool_use", "name": "Bash"}})), StreamStep::Other);
        assert_eq!(stream_step(&json!({"type": "content_block_start", "content_block": {"type": "thinking"}})), StreamStep::Other);
        assert_eq!(
            stream_step(&json!({"type": "content_block_delta", "index": 2, "delta": {"type": "text_delta", "text": "при"}})),
            StreamStep::Delta { index: 2, token: true, text: Some("при".into()) }
        );
        assert_eq!(
            stream_step(&json!({"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": "хм"}})),
            StreamStep::Delta { index: 0, token: true, text: None }
        );
        assert_eq!(
            stream_step(&json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{"}})),
            StreamStep::Delta { index: 1, token: false, text: None }
        );
        assert_eq!(stream_step(&json!({"type": "content_block_delta"})), StreamStep::Other);
        assert_eq!(stream_step(&json!({"type": "message_stop"})), StreamStep::Other);
    }

    #[test]
    fn error_texts() {
        assert_eq!(assistant_error("rate_limit", "BotHub", None, None), "Упёрлись в лимит запросов BotHub. Подождите и повторите.");
        assert_eq!(assistant_error("unknown", "Claude", None, Some("  boom ")), "Ошибка Claude: boom");
        assert!(assistant_error("", "Claude", None, None).contains("без подробностей"));
        assert_eq!(assistant_error("weird_code", "Cursor", None, None), "Ошибка Cursor: weird_code");
        assert!(stderr_error("Error: socket hang up"));
        assert!(!stderr_error("loading settings"));
        assert!(rejects_images("This model does not support image input"));
        assert!(!rejects_images("rate limit exceeded"));
    }
}
