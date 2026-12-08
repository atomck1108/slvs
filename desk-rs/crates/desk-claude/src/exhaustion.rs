//! Деньги или квота провайдера кончились: BotHub `NOT_ENOUGH_TOKENS` / «Balance is below zero»,
//! CLIProxy `auth_unavailable … no auth available` (все учётки провайдера выключены), исчерпанная
//! квота Cursor, HTTP 402. Повторять такой запрос бесполезно: сессия прерывает ход, показывает
//! понятную полосу и сообщает панели, какой провайдер исчерпан.
//!
//! Маршрут модели — префикс плагина CLIProxy (`bothub/…`, `cursor/…`); без префикса у Claude —
//! подписка Claude. Им подписываются ошибки: «Ошибка BotHub», а не «Ошибка Claude».

use serde::{Deserialize, Serialize};

/// Провайдер, у которого кончились деньги или квота.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderExhausted {
    /// Маршрут: `bothub`, `cursor`, `claude` или имя провайдера из ошибки CLIProxy.
    pub provider: String,
    /// «BotHub», «Cursor», «Claude».
    pub label: String,
    /// `balance` — кончились деньги, `quota` — квота, `no_auth` — у CLIProxy нет рабочей учётки.
    pub kind: String,
    /// Коротко по-русски: «баланс исчерпан (ниже нуля)».
    pub reason: String,
    /// Текст ошибки провайдера (обрезан).
    pub detail: String,
    pub at: String,
}

impl ProviderExhausted {
    /// Полоса в чате: «BotHub: баланс исчерпан (ниже нуля) — пополните или смените модель».
    pub fn bar_text(&self) -> String {
        let fix = match self.kind.as_str() {
            "quota" => "дождитесь новой квоты или смените модель",
            "no_auth" => "проверьте учётку в CLIProxy или смените модель",
            _ => "пополните или смените модель",
        };
        format!("{}: {} — {fix}", self.label, self.reason)
    }
}

/// Маршрут модели: `bothub`, `cursor`, `apikey-fan`, `claude` (подписка: без префикса, алиасы и по
/// умолчанию) или `other`.
pub fn route_of(model: Option<&str>) -> &'static str {
    let m = model.map(str::trim).unwrap_or("").to_ascii_lowercase();
    if let Some((route, _)) = m.split_once('/') {
        return match route {
            "bothub" => "bothub",
            "cursor" => "cursor",
            "apikey-fan" => "apikey-fan",
            _ => "other",
        };
    }
    if m.is_empty() || m == "default" || m == "opusplan" || ["claude", "opus", "sonnet", "haiku", "fable"].iter().any(|p| m.starts_with(p)) {
        "claude"
    } else {
        "other"
    }
}

/// Подпись маршрута: «BotHub», «Cursor», «Claude»; остальное — «модели».
pub fn route_label(route: &str) -> &'static str {
    match route {
        "bothub" => "BotHub",
        "cursor" => "Cursor",
        "apikey-fan" => "APIKey Fan",
        "claude" => "Claude",
        _ => "модели",
    }
}

use crate::util::clip_trimmed as clip;

/// Провайдер из текста ошибки CLIProxy: `providers=openai-compatible-bothub`, `model=bothub/…`.
fn provider_in(text: &str) -> Option<&'static str> {
    let t = text.to_ascii_lowercase();
    if let Some(i) = t.find("model=") {
        let rest = &t[i + 6..];
        let model: String = rest.chars().take_while(|c| !c.is_whitespace() && *c != ';' && *c != ',' && *c != ')').collect();
        match route_of(Some(&model)) {
            "bothub" => return Some("bothub"),
            "cursor" => return Some("cursor"),
            "apikey-fan" => return Some("apikey-fan"),
            _ => {}
        }
    }
    if t.contains("providers=") || t.contains("provider=") {
        if t.contains("bothub") {
            return Some("bothub");
        }
        if t.contains("cursor") {
            return Some("cursor");
        }
        if t.contains("providers=claude") || t.contains("provider=claude") {
            return Some("claude");
        }
    }
    if t.contains("not_enough_tokens") || t.contains("bothub") {
        return Some("bothub");
    }
    None
}

fn balance_words(t: &str, status: Option<i64>) -> bool {
    t.contains("not_enough_tokens")
        || t.contains("below zero")
        || t.contains("insufficient balance")
        || t.contains("insufficient account balance")
        || t.contains("insufficient_balance")
        || t.contains("insufficient funds")
        || t.contains("insufficient_quota")
        || t.contains("credit balance is too low")
        || t.contains("payment required")
        || t.contains("недостаточно средств")
        || status == Some(402)
        || t.contains("status 402")
        || t.contains("402 payment")
        || t.contains("\"error_status\":402")
}

fn quota_words(t: &str) -> bool {
    t.contains("quota exceeded")
        || t.contains("quota exhausted")
        || t.contains("exceeded your quota")
        || t.contains("usage limit reached")
        || t.contains("monthly limit")
        || (t.contains("cursor") && (t.contains("limit reached") || t.contains("out of requests") || t.contains("usage limit")))
}

/// «Денежная» ошибка (баланс, квота, нет учётки) — `t` в нижнем регистре.
pub fn money_words(t: &str, status: Option<i64>) -> bool {
    balance_words(t, status) || quota_words(t) || t.contains("auth_unavailable") || t.contains("no auth available")
}

/// Ошибка — кончились деньги, квота или рабочие учётки провайдера. `model` — модель сессии: по ней
/// маршрут, если в тексте ошибки его нет. `status` — HTTP-статус, если известен.
pub fn detect(text: &str, status: Option<i64>, model: Option<&str>) -> Option<ProviderExhausted> {
    let t = text.to_ascii_lowercase();
    let below_zero = t.contains("below zero");
    let balance = balance_words(&t, status);
    let quota = quota_words(&t);
    let no_auth = t.contains("auth_unavailable") || t.contains("no auth available");
    if !(balance || quota || no_auth) {
        return None;
    }
    // Ключ APIKeyFan — учётка внутри провайдера `claude` шлюза: ошибка называет `providers=claude`,
    // но кончились деньги ключа, а не подписки. Маршрут — по модели сессии.
    let provider = match provider_in(text) {
        Some("claude") if route_of(model) == "apikey-fan" => "apikey-fan",
        Some(p) => p,
        None => route_of(model),
    };
    // BotHub — агрегатор: пустая НАША учётка — только `NOT_ENOUGH_TOKENS`. Всё остальное («403
    // Insufficient account balance», 402, квота, нет учётки) приходит от провайдера за моделью — это
    // отказ одной модели `bothub/…` (`crate::failover`, `model_limit`: «модель недоступна у
    // провайдера BotHub»), а не исчерпание всего маршрута.
    if provider == "bothub" && !t.contains("not_enough_tokens") {
        return None;
    }
    // «Insufficient account balance» от одного вызова — тоже отказ модели, а не пустая учётка.
    if t.contains("insufficient account balance") && !below_zero {
        return None;
    }
    let (kind, reason) = if balance {
        ("balance", if below_zero { "баланс исчерпан (ниже нуля)" } else { "баланс исчерпан" })
    } else if quota {
        ("quota", "квота исчерпана")
    } else {
        ("no_auth", "нет рабочей учётки в CLIProxy (все выключены или в лимите)")
    };
    Some(ProviderExhausted {
        provider: provider.to_string(),
        label: route_label(provider).to_string(),
        kind: kind.into(),
        reason: reason.into(),
        detail: clip(text, 400),
        at: crate::util::now_iso(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTHUB_503: &str = "API Error: 503 auth_unavailable: no auth available (providers=openai-compatible-bothub, model=bothub/claude-opus-5.5; last upstream error: NOT_ENOUGH_TOKENS: Balance is below zero)";

    #[test]
    fn bothub_out_of_money() {
        let e = detect(BOTHUB_503, Some(503), Some("bothub/claude-opus-5.5")).unwrap();
        assert_eq!((e.provider.as_str(), e.label.as_str(), e.kind.as_str()), ("bothub", "BotHub", "balance"));
        assert_eq!(e.bar_text(), "BotHub: баланс исчерпан (ниже нуля) — пополните или смените модель");
        // Тот же текст без модели сессии: маршрут — из ошибки.
        assert_eq!(detect(BOTHUB_503, None, None).unwrap().provider, "bothub");
        assert_eq!(detect("NOT_ENOUGH_TOKENS: Balance is below zero", None, Some("claude-opus-5")).unwrap().provider, "bothub");
    }

    #[test]
    fn other_exhaustion() {
        let e = detect("503 auth_unavailable: no auth available (providers=cursor, model=cursor/gpt-5)", None, None).unwrap();
        assert_eq!((e.provider.as_str(), e.kind.as_str()), ("cursor", "no_auth"));
        let e = detect("Cursor: usage limit reached for this month", None, Some("cursor/claude-4.5-sonnet")).unwrap();
        assert_eq!((e.provider.as_str(), e.kind.as_str()), ("cursor", "quota"));
        let e = detect("Payment Required", Some(402), Some("cursor/gpt-5")).unwrap();
        assert_eq!((e.provider.as_str(), e.kind.as_str()), ("cursor", "balance"));
    }

    #[test]
    fn bothub_account_only_by_not_enough_tokens() {
        // Правило владельца: пустая учётка BotHub — только `NOT_ENOUGH_TOKENS`.
        assert_eq!(detect("NOT_ENOUGH_TOKENS", None, Some("bothub/x")).unwrap().provider, "bothub");
        for t in [
            "Failed to authenticate. API Error: 403 Insufficient account balance",
            "Payment Required",
            "503 auth_unavailable: no auth available (providers=openai-compatible-bothub, model=bothub/x)",
            "quota exceeded",
        ] {
            assert!(detect(t, Some(402), Some("bothub/x")).is_none(), "{t}");
        }
        // У других маршрутов «Insufficient account balance» одного вызова — тоже не учётка.
        assert!(detect("403 Insufficient account balance", Some(403), Some("cursor/gpt-5")).is_none());
    }

    /// Пустой ключ APIKeyFan (учётка внутри провайдера `claude`) — отметка его маршрута, не подписки.
    #[test]
    fn apikey_fan_balance_is_not_claude_subscription() {
        const FAN_503: &str = "API Error: 503 auth_unavailable: no auth available (providers=claude; last upstream error: INSUFFICIENT_BALANCE)";
        let e = detect(FAN_503, Some(503), Some("apikey-fan/claude-opus-5-5")).unwrap();
        assert_eq!((e.provider.as_str(), e.label.as_str()), ("apikey-fan", "APIKey Fan"));
        let with_model = "503 auth_unavailable: no auth available (providers=claude, model=apikey-fan/claude-opus-5-5)";
        assert_eq!(detect(with_model, None, None).unwrap().provider, "apikey-fan");
        // Та же ошибка в сессии подписки — по-прежнему Claude.
        assert_eq!(detect(FAN_503, Some(503), Some("claude-opus-5-5")).unwrap().provider, "claude");
    }

    #[test]
    fn ordinary_errors_are_not_exhaustion() {
        for t in ["server_error", "API Error: Stream idle timeout - partial response received", "overloaded_error: Overloaded", "rate_limit_error: 429 Too Many Requests"] {
            assert!(detect(t, Some(500), Some("bothub/claude-opus-5.5")).is_none(), "{t}");
        }
    }

    #[test]
    fn routes() {
        assert_eq!(route_of(Some("bothub/claude-opus-5.5")), "bothub");
        assert_eq!(route_of(Some("cursor/claude-4.5-sonnet")), "cursor");
        assert_eq!(route_of(Some("claude-sonnet-4-5")), "claude");
        assert_eq!(route_of(None), "claude");
        assert_eq!(route_of(Some("anthropic/claude-opus-5.5")), "other");
        assert_eq!(route_of(Some("gpt-5")), "other");
    }
}
