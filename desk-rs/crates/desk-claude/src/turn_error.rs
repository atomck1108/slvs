//! Понятный текст ошибки хода вместо служебного кода Claude Code.
//!
//! `[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use` — диагностика
//! CLI при итоге `error_during_execution` («ошибка во время выполнения», EDE): цикл хода
//! закончился, а последним в разговоре осталось сообщение `user` (результат инструмента), на
//! которое модель так и не ответила (`last_content_type=n/a` — ответа нет), при том что прошлый
//! ответ модели закончился вызовом инструмента (`stop_reason=tool_use`). Так бывает, когда вызов
//! инструмента прервали (прерывание, закрытие процесса), хук или запрос разрешения не ответил,
//! или после результата инструмента запрос к модели оборвался — ошибка или пустой ответ API,
//! прокси (CLIProxy) не перевёл ответ провайдера. Разговор при этом цел: его можно продолжить.

/// Объяснение ошибки хода: текст для ленты и что предложить.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explained {
    pub text: String,
    /// `continue` — показать «Продолжить».
    pub recover: Option<&'static str>,
}

/// Поле `key=value` диагностики.
fn field<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    raw.split_whitespace().find_map(|w| w.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
}

/// Человеческий текст для известных служебных ошибок; `None` — показывать как есть.
pub fn explain(subtype: &str, raw: &str) -> Option<Explained> {
    if raw.contains("[ede_diagnostic]") {
        let result_type = field(raw, "result_type").unwrap_or("?");
        let stop = field(raw, "stop_reason").unwrap_or("?");
        let text = if result_type == "user" && stop == "tool_use" {
            "Ход оборвался посреди вызова инструмента: модель вызвала инструмент, его результат записан, \
             но ответа модели на него не пришло. Обычно это прерванный вызов, хук или разрешение, которые \
             не ответили, или оборванный/пустой ответ модели через прокси. Разговор цел — «Продолжить» \
             попросит модель доделать с того же места."
                .to_string()
        } else {
            format!(
                "Claude Code закончил ход ошибкой выполнения (последнее сообщение: {result_type}, причина остановки: {stop}). \
                 Разговор цел — «Продолжить» попросит модель доделать с того же места."
            )
        };
        return Some(Explained { text, recover: Some("continue") });
    }
    if subtype == "error_during_execution" && raw.trim().is_empty() {
        return Some(Explained {
            text: "Claude Code закончил ход ошибкой выполнения без подробностей. Разговор цел — «Продолжить» попросит модель доделать с того же места.".into(),
            recover: Some("continue"),
        });
    }
    None
}

/// Ошибка хода — сбой связи (прокси, обрыв потока), а не отказ модели: ход можно продолжить.
/// Лимиты, деньги и «модель не поддерживается» сюда не входят — их решает переключение модели.
pub fn transient(text: &str) -> bool {
    let t = text.to_lowercase();
    if t.contains("429") || t.contains("rate limit") || t.contains("usage limit") || t.contains("not supported") || t.contains("insufficient") {
        return false;
    }
    ["stream idle timeout", "econnreset", "socket hang up", "connection reset", "connection closed", "premature close", "upstream connect error", "502 bad gateway", "503 service unavailable", "504 gateway", "fetch failed", "network error"]
        .iter()
        .any(|k| t.contains(k))
}

/// Сообщение для «Продолжить» после оборванного хода.
pub const CONTINUE_PROMPT: &str = "The previous turn broke off in the middle of a tool call: the result may not have arrived. \
Check what is already done and continue from where you stopped.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_errors() {
        assert!(transient("API Error: Stream idle timeout - no chunks received"));
        assert!(transient("upstream error: 502 Bad Gateway from cursor"));
        assert!(!transient("API Error: 429 rate_limit_error"));
        assert!(!transient("model fake-x is not supported"));
    }

    #[test]
    fn ede_tool_use_is_explained_with_continue() {
        let e = explain("error_during_execution", "[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=tool_use").unwrap();
        assert!(e.text.starts_with("Ход оборвался посреди вызова инструмента"), "{}", e.text);
        assert!(!e.text.contains("ede_diagnostic"));
        assert_eq!(e.recover, Some("continue"));
        let other = explain("error_during_execution", "[ede_diagnostic] result_type=assistant last_content_type=text stop_reason=end_turn").unwrap();
        assert!(other.text.contains("assistant") && other.text.contains("end_turn"), "{}", other.text);
        assert_eq!(explain("error_during_execution", "  ").unwrap().recover, Some("continue"));
        assert_eq!(explain("error_max_turns", "Reached max turns"), None);
        assert_eq!(explain("success", ""), None);
    }
}
