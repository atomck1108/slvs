//! Токены хода: сколько Claude Code потратил за ход (для моделей без цены, например `cursor/*`).
//!
//! Источников два, и оба неидеальны:
//! * `usage` у сообщений `assistant` — по одному на вызов API (`message.id`), но Claude Code
//!   присылает их по блокам контента, и `output_tokens` там бывает неокончательным;
//! * `usage` у `result` — итог, но в долгой сессии (stream-json) он может оказаться накопленным
//!   с начала сессии, как `total_cost_usd`.
//!
//! [`turn_usage`] берёт итог `result` и решает, накопленный он или за ход: какой из вариантов
//! (как есть или разница с прошлым итогом) ближе по входным токенам к сумме вызовов API хода.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Токены Anthropic Messages API.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
}

fn field(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0).map(|n| n.round() as u64).unwrap_or(0)
}

impl TokenUsage {
    /// `{input_tokens, output_tokens, cache_read_input_tokens, cache_creation_input_tokens}`.
    pub fn from_value(v: &Value) -> Option<TokenUsage> {
        if !v.is_object() {
            return None;
        }
        Some(TokenUsage {
            input_tokens: field(v, "input_tokens"),
            output_tokens: field(v, "output_tokens"),
            cache_read_tokens: field(v, "cache_read_input_tokens"),
            cache_creation_tokens: field(v, "cache_creation_input_tokens"),
        })
    }

    /// Всё, что ушло в модель: вход и кэш.
    pub fn prompt(&self) -> u64 {
        self.input_tokens + self.cache_read_tokens + self.cache_creation_tokens
    }

    pub fn total(&self) -> u64 {
        self.prompt() + self.output_tokens
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    fn add(&mut self, o: &TokenUsage) {
        self.input_tokens += o.input_tokens;
        self.output_tokens += o.output_tokens;
        self.cache_read_tokens += o.cache_read_tokens;
        self.cache_creation_tokens += o.cache_creation_tokens;
    }

    /// `self - o`, если ни одно поле не уменьшилось.
    fn minus(&self, o: &TokenUsage) -> Option<TokenUsage> {
        Some(TokenUsage {
            input_tokens: self.input_tokens.checked_sub(o.input_tokens)?,
            output_tokens: self.output_tokens.checked_sub(o.output_tokens)?,
            cache_read_tokens: self.cache_read_tokens.checked_sub(o.cache_read_tokens)?,
            cache_creation_tokens: self.cache_creation_tokens.checked_sub(o.cache_creation_tokens)?,
        })
    }
}

/// Вызовы API текущего хода: `message.id` → последний `usage` этого сообщения.
#[derive(Debug, Default)]
pub struct TurnCalls {
    calls: HashMap<String, TokenUsage>,
}

impl TurnCalls {
    pub fn record(&mut self, message_id: Option<&str>, usage: Option<&Value>) {
        let (Some(id), Some(u)) = (message_id, usage.and_then(TokenUsage::from_value)) else { return };
        let slot = self.calls.entry(id.to_string()).or_default();
        // Блоки одного сообщения: вход одинаковый, выход растёт — берём наибольший.
        slot.input_tokens = slot.input_tokens.max(u.input_tokens);
        slot.output_tokens = slot.output_tokens.max(u.output_tokens);
        slot.cache_read_tokens = slot.cache_read_tokens.max(u.cache_read_tokens);
        slot.cache_creation_tokens = slot.cache_creation_tokens.max(u.cache_creation_tokens);
    }

    /// Сумма вызовов хода; счётчик очищается.
    pub fn take(&mut self) -> Option<TokenUsage> {
        if self.calls.is_empty() {
            return None;
        }
        let mut sum = TokenUsage::default();
        for u in self.calls.values() {
            sum.add(u);
        }
        self.calls.clear();
        Some(sum)
    }
}

/// Токены хода. `result` — `usage` из `result`, `last` — прошлый такой итог в этой сессии,
/// `calls` — сумма вызовов API хода.
pub fn turn_usage(result: Option<TokenUsage>, last: Option<TokenUsage>, calls: Option<TokenUsage>) -> Option<TokenUsage> {
    let Some(r) = result.filter(|r| !r.is_empty()) else { return calls.filter(|c| !c.is_empty()) };
    let Some(diff) = last.and_then(|l| r.minus(&l)) else { return Some(r) };
    let Some(c) = calls else { return Some(r) };
    let dist = |u: &TokenUsage| u.prompt().abs_diff(c.prompt());
    Some(if dist(&diff) < dist(&r) { diff } else { r })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn u(i: u64, o: u64, r: u64, c: u64) -> TokenUsage {
        TokenUsage { input_tokens: i, output_tokens: o, cache_read_tokens: r, cache_creation_tokens: c }
    }

    #[test]
    fn parses_anthropic_usage() {
        let v = json!({"input_tokens": 10, "output_tokens": 5, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 7, "server_tool_use": {}});
        assert_eq!(TokenUsage::from_value(&v), Some(u(10, 5, 100, 7)));
        assert_eq!(TokenUsage::from_value(&json!({})), Some(TokenUsage::default()));
        assert_eq!(TokenUsage::from_value(&Value::Null), None);
        assert_eq!(u(10, 5, 100, 7).total(), 122);
    }

    #[test]
    fn calls_dedupe_blocks_of_one_message() {
        let mut t = TurnCalls::default();
        t.record(Some("m1"), Some(&json!({"input_tokens": 10, "output_tokens": 1, "cache_read_input_tokens": 50})));
        t.record(Some("m1"), Some(&json!({"input_tokens": 10, "output_tokens": 30, "cache_read_input_tokens": 50})));
        t.record(Some("m2"), Some(&json!({"input_tokens": 3, "output_tokens": 4})));
        t.record(None, Some(&json!({"input_tokens": 1000})));
        t.record(Some("m3"), None);
        assert_eq!(t.take(), Some(u(13, 34, 50, 0)));
        assert_eq!(t.take(), None);
    }

    #[test]
    fn result_usage_per_turn_or_cumulative() {
        // Первый ход: итог как есть.
        assert_eq!(turn_usage(Some(u(100, 10, 0, 0)), None, Some(u(100, 3, 0, 0))), Some(u(100, 10, 0, 0)));
        // Итог за ход (не накопленный): ближе к сумме вызовов он сам.
        assert_eq!(turn_usage(Some(u(120, 8, 0, 0)), Some(u(100, 10, 0, 0)), Some(u(120, 2, 0, 0))), Some(u(120, 8, 0, 0)));
        // Накопленный итог: разница с прошлым.
        assert_eq!(turn_usage(Some(u(220, 18, 0, 0)), Some(u(100, 10, 0, 0)), Some(u(120, 2, 0, 0))), Some(u(120, 8, 0, 0)));
        // Итог уменьшился — точно за ход.
        assert_eq!(turn_usage(Some(u(50, 5, 0, 0)), Some(u(100, 10, 0, 0)), Some(u(50, 5, 0, 0))), Some(u(50, 5, 0, 0)));
        // Нет итога — сумма вызовов; ничего нет — ничего.
        assert_eq!(turn_usage(None, None, Some(u(1, 2, 3, 4))), Some(u(1, 2, 3, 4)));
        assert_eq!(turn_usage(Some(TokenUsage::default()), None, None), None);
    }
}
