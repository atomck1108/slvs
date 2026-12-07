//! Повод панели сменить модель сессии самой (`desk-server/src/failover.rs`): провайдер исчерпан
//! (деньги, квота, нет учётки — `crate::exhaustion`), лимит запросов с долгим сбросом (подписка
//! Claude «usage limit reached», 429 с `retry-after` от 5 мин, 429 после N повторов), модель
//! недоступна (400 «not supported», 404 / `model_not_found`), 5xx одного провайдера после N повторов.
//!
//! Не повод: прерывание владельцем, ошибки инструментов, короткий 429, разовый 5xx, отказ в картинках.
//! Сессия сама ход не прерывает (кроме исчерпания — оно и раньше прерывало): решает панель, есть ли
//! куда переключиться, и вызывает «сменить модель и повторить».

use serde::{Deserialize, Serialize};

/// Сколько повторов CLI с 5xx/429 подряд — повод переключиться (`models.fallback.serverErrorRetries`).
pub const DEFAULT_RETRIES: u64 = 3;

/// Вид повода «запрос слишком большой» (`crate::oversize`).
pub const CONTEXT_TOO_LARGE: &str = "context_too_large";

/// Вид повода «отказала одна модель» (не вся учётка провайдера): остывает только она.
pub const MODEL_LIMIT: &str = "model_limit";

/// «Учётки модели на остывании» со сбросом не раньше, чем через это время, — повод (секунды).
const COOLING_MIN_SECS: i64 = 60;

/// 429 со сбросом не раньше, чем через это время, — «долгий» лимит (секунды).
const LONG_RESET_SECS: i64 = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailoverTrigger {
    /// `exhausted`, `rate_limit`, `model_unavailable`, `server_errors`.
    pub kind: String,
    /// Маршрут, к которому относится: `claude`, `bothub`, `cursor`, `other`.
    pub provider: String,
    /// «Claude», «BotHub», «Cursor», «модели».
    pub label: String,
    /// Коротко по-русски: «лимит 95 %», «баланс исчерпан (ниже нуля)», «модель недоступна».
    pub reason: String,
    /// Текст ошибки (обрезан).
    pub detail: String,
    /// До какого времени провайдер недоступен (ISO), если известно.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    pub at: String,
}

use crate::util::clip_trimmed as clip;

/// Время сброса из текста: «usage limit reached|1731600000» (Claude Code), `retry-after: 900`,
/// `"retry_after": 900`, «try again in 15 minutes». `None` — не нашли.
pub fn reset_in(text: &str, now: chrono::DateTime<chrono::Utc>) -> Option<chrono::DateTime<chrono::Utc>> {
    let t = text.to_ascii_lowercase();
    let digits = |s: &str| -> Option<i64> {
        let n: String = s.trim_start_matches([' ', ':', '=', '"']).chars().take_while(|c| c.is_ascii_digit()).collect();
        n.parse().ok()
    };
    if let Some(i) = t.find("limit reached|") {
        if let Some(epoch) = digits(&t[i + "limit reached|".len()..]) {
            return chrono::DateTime::<chrono::Utc>::from_timestamp(epoch, 0);
        }
    }
    for key in ["retry-after", "retry_after", "retry after"] {
        if let Some(i) = t.find(key) {
            if let Some(secs) = digits(&t[i + key.len()..]) {
                return Some(now + chrono::Duration::seconds(secs));
            }
        }
    }
    // CLIProxy: «All credentials for model X are cooling down … (reset after 29m4s)», а также
    // «resets in 1h2m3s», «reset in 45s».
    for key in ["reset after ", "resets in ", "reset in ", "resets after "] {
        if let Some(i) = t.find(key) {
            if let Some(secs) = go_duration(&t[i + key.len()..]) {
                return Some(now + chrono::Duration::seconds(secs));
            }
        }
    }
    if let Some(i) = t.find("try again in ") {
        let rest = &t[i + "try again in ".len()..];
        if let Some(n) = digits(rest) {
            let unit = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
            let secs = if unit.starts_with("hour") || unit.starts_with('h') {
                n * 3600
            } else if unit.starts_with("min") || unit.starts_with('m') {
                n * 60
            } else {
                n
            };
            return Some(now + chrono::Duration::seconds(secs));
        }
    }
    None
}

/// Длительность в духе Go в начале строки: «29m4s», «1h2m3s», «45s», «29m», «1.5s» → секунды
/// (доли отброшены). `None` — в начале нет длительности.
fn go_duration(s: &str) -> Option<i64> {
    let mut total = 0f64;
    let mut num = String::new();
    let mut any = false;
    let mut chars = s.trim_start().chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            chars.next();
            continue;
        }
        if num.is_empty() {
            break;
        }
        let n: f64 = num.parse().ok()?;
        chars.next();
        let mult = match c {
            'h' => 3600.0,
            'm' if chars.peek() == Some(&'s') => {
                chars.next();
                0.001
            }
            'm' => 60.0,
            's' => 1.0,
            _ => return None,
        };
        total += n * mult;
        num.clear();
        any = true;
    }
    any.then_some(total as i64)
}

/// Исчерпание провайдера — тоже повод (с временем сброса, если оно есть в тексте).
pub fn from_exhausted(e: &crate::exhaustion::ProviderExhausted) -> FailoverTrigger {
    let until = reset_in(&e.detail, chrono::Utc::now()).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    FailoverTrigger {
        kind: "exhausted".into(),
        provider: e.provider.clone(),
        label: e.label.clone(),
        reason: e.reason.clone(),
        detail: e.detail.clone(),
        until,
        at: e.at.clone(),
    }
}

fn trigger(kind: &str, model: Option<&str>, reason: &str, text: &str, until: Option<String>) -> FailoverTrigger {
    let provider = crate::exhaustion::route_of(model);
    FailoverTrigger {
        kind: kind.into(),
        provider: provider.into(),
        label: crate::exhaustion::route_label(provider).into(),
        reason: reason.into(),
        detail: clip(text, 400),
        until,
        at: crate::util::now_iso(),
    }
}

/// Модель недоступна: 404 с моделью, `model_not_found`, «unknown model», 400 «… not supported» про модель.
fn model_unavailable(t: &str, status: Option<i64>) -> bool {
    if crate::session::rejects_images(t) {
        return false;
    }
    let about_model = t.contains("model");
    t.contains("model_not_found")
        || t.contains("unknown model")
        || t.contains("no such model")
        || t.contains("invalid model")
        || t.contains("unsupported model")
        || (about_model && (t.contains("does not exist") || t.contains("not found") || t.contains("is not available")))
        || (about_model && t.contains("not supported"))
        || (about_model && (status == Some(404) || t.contains("404")) && t.contains("error"))
}

/// Отказ модели по деньгам без признака пустой учётки: «Insufficient account balance» (403 на одну
/// модель), у BotHub — любые «денежные» ошибки без `NOT_ENOUGH_TOKENS`.
///
/// BotHub — агрегатор: всё, кроме `NOT_ENOUGH_TOKENS`, приходит от провайдера за этой моделью
/// («403 Insufficient account balance» — учётка того провайдера, а не наша). Поэтому остывает только
/// эта модель `bothub/…` (не весь маршрут и не «наш баланс»), а в заметках — «модель недоступна у
/// провайдера BotHub», а не «баланс исчерпан».
fn model_refused(t: &str, status: Option<i64>, model: Option<&str>) -> bool {
    if t.contains("not_enough_tokens") {
        return false;
    }
    if t.contains("insufficient account balance") {
        return true;
    }
    let bothub = crate::exhaustion::route_of(model) == "bothub" || t.contains("bothub");
    bothub && crate::exhaustion::money_words(t, status)
}

/// Повод по тексту ошибки API (не исчерпание — его ловит `crate::exhaustion`). `status` — HTTP, если известен.
pub fn detect(text: &str, status: Option<i64>, model: Option<&str>) -> Option<FailoverTrigger> {
    let t = text.to_ascii_lowercase();
    let now = chrono::Utc::now();
    // Запрос не пролез к провайдеру (4 МиБ Cursor, 413, окно): не модель виновата — сначала новый
    // разговор с передачей дел на той же модели (`desk-server/src/failover.rs`).
    if crate::oversize::too_large(text, status) {
        let provider = crate::oversize::provider_of(text, model);
        return Some(FailoverTrigger {
            kind: CONTEXT_TOO_LARGE.into(),
            provider: provider.into(),
            label: crate::exhaustion::route_label(provider).into(),
            reason: crate::oversize::reason(provider),
            detail: clip(text, 400),
            until: None,
            at: crate::util::now_iso(),
        });
    }
    // Отказ одной модели, а не учётки: «403 Insufficient account balance» и остальные «денежные»
    // ошибки BotHub без `NOT_ENOUGH_TOKENS` (их `crate::exhaustion` не считает исчерпанием). Остывает
    // только эта модель, остальные модели провайдера — в цепочке.
    if model_refused(&t, status, model) {
        let label = crate::exhaustion::route_label(crate::exhaustion::route_of(model));
        return Some(trigger(MODEL_LIMIT, model, &format!("модель недоступна у провайдера {label}"), text, None));
    }
    // CLIProxy: все учётки модели на остывании — сброс в тексте («reset after 29m4s»). Повторы
    // CLI в ту же модель бесполезны: уже от минуты — смена модели и остывание до сброса.
    let cooling = t.contains("cooling down") || t.contains("resource_exhausted");
    if cooling {
        let reset = reset_in(text, now);
        match reset {
            Some(r) if (r - now).num_seconds() < COOLING_MIN_SECS => return None,
            Some(r) => {
                let hhmm = r.with_timezone(&chrono::Local).format("%H:%M");
                return Some(trigger("rate_limit", model, &format!("лимит модели до {hhmm}"), text, Some(r.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))));
            }
            None => return Some(trigger("rate_limit", model, "лимит модели (учётки на остывании)", text, None)),
        }
    }
    let rate = status == Some(429) || t.contains("429") || t.contains("rate_limit") || t.contains("rate limit") || t.contains("hit your limit") || t.contains("limit reached|");
    if rate {
        if let Some(reset) = reset_in(text, now).filter(|r| (*r - now).num_seconds() >= LONG_RESET_SECS) {
            let until = reset.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
            let hhmm = reset.with_timezone(&chrono::Local).format("%H:%M");
            return Some(trigger("rate_limit", model, &format!("лимит до {hhmm}"), text, Some(until)));
        }
        if t.contains("hit your limit") || t.contains("limit reached|") {
            return Some(trigger("rate_limit", model, "лимит подписки исчерпан", text, None));
        }
        return None;
    }
    if model_unavailable(&t, status) {
        return Some(trigger("model_unavailable", model, "модель недоступна", text, None));
    }
    None
}

/// Повтор запроса CLI (`system/api_retry`): 5xx или 429 на `attempt` ≥ `retries` — повод.
pub fn on_retry(status: Option<i64>, error: &str, attempt: u64, retries: u64, model: Option<&str>) -> Option<FailoverTrigger> {
    if retries == 0 || attempt < retries {
        return None;
    }
    let e = error.to_ascii_lowercase();
    if status.is_some_and(|s| (500..600).contains(&s)) || e == "server_error" || e == "overloaded" || e.contains("overloaded") {
        let what = status.map(|s| format!("HTTP {s}")).unwrap_or_else(|| error.to_string());
        return Some(trigger("server_errors", model, &format!("ошибки сервера ({what}) {attempt} раза подряд"), error, None));
    }
    if status == Some(429) || e == "rate_limit" {
        return Some(trigger("rate_limit", model, &format!("лимит запросов (429) {attempt} раза подряд"), error, None));
    }
    None
}

/// Подпись причины для заметок: «Claude недоступен (лимит до 17:40)».
pub fn headline(t: &FailoverTrigger) -> String {
    if t.kind == CONTEXT_TOO_LARGE || t.kind == MODEL_LIMIT {
        return upper_first(&t.reason);
    }
    let who = if t.provider == "other" { "Модель".to_string() } else { t.label.clone() };
    format!("{who} недоступен ({})", t.reason)
}

/// «запрос…» → «Запрос…».
pub fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_is_context_too_large() {
        let t = detect("API Error: 400 executor envelope exceeds 4 MiB", None, Some("opus")).unwrap();
        assert_eq!((t.kind.as_str(), t.provider.as_str()), (CONTEXT_TOO_LARGE, "cursor"));
        assert_eq!(headline(&t), "Запрос слишком большой для Cursor");
        assert_eq!(detect("prompt is too long", Some(400), Some("bothub/gpt-5")).unwrap().provider, "bothub");
    }

    #[test]
    fn rate_limit_needs_long_reset() {
        let soon = (chrono::Utc::now() + chrono::Duration::hours(2)).timestamp();
        let t = detect(&format!("Claude AI usage limit reached|{soon}"), None, Some("opus")).unwrap();
        assert_eq!((t.kind.as_str(), t.provider.as_str()), ("rate_limit", "claude"));
        assert!(t.until.is_some() && t.reason.starts_with("лимит до "));
        let t = detect("API Error: 429 rate_limit_error, retry-after: 1800", Some(429), Some("cursor/gpt-5")).unwrap();
        assert_eq!(t.provider, "cursor");
        // Короткий 429 — не повод: CLI сам повторит.
        assert!(detect("rate_limit_error: 429 Too Many Requests", Some(429), Some("opus")).is_none());
        assert!(detect("429, retry-after: 20", Some(429), Some("opus")).is_none());
        assert!(detect("429 try again in 30 minutes", None, None).unwrap().until.is_some());
    }

    /// Ночной журнал владельца: CLIProxy «All credentials … cooling down (reset after 29m4s)».
    const COOLING: &str = "API Error: Request rejected (429) · All credentials for model cursor/claude-4-sonnet are cooling down (last error: cursor_plugin_error: Cursor stream failed: resource_exhausted) (reset after 29m4s)";

    #[test]
    fn go_durations() {
        let now = chrono::Utc::now();
        let secs = |t: &str| reset_in(t, now).map(|r| (r - now).num_seconds());
        assert_eq!(secs("(reset after 29m4s)"), Some(29 * 60 + 4));
        assert_eq!(secs("reset after 1h2m3s"), Some(3723));
        assert_eq!(secs("reset after 45s"), Some(45));
        assert_eq!(secs("reset after 29m"), Some(29 * 60));
        assert_eq!(secs("resets in 1.5s"), Some(1));
        assert_eq!(secs("reset after 250ms"), Some(0));
        assert_eq!(secs("reset after soon"), None);
    }

    #[test]
    fn cliproxy_cooling_down_is_rate_limit_until_reset() {
        let now = chrono::Utc::now();
        let t = detect(COOLING, Some(429), Some("cursor/claude-4-sonnet")).expect("повод");
        assert_eq!((t.kind.as_str(), t.provider.as_str()), ("rate_limit", "cursor"));
        let until = chrono::DateTime::parse_from_rfc3339(t.until.as_deref().unwrap()).unwrap();
        assert!(((until.with_timezone(&chrono::Utc) - now).num_seconds() - (29 * 60 + 4)).abs() <= 2);
        // Короткое остывание — CLI сам дождётся; без сброса — всё равно повод (по умолчанию 30 мин).
        assert!(detect("All credentials for model x are cooling down (reset after 20s)", Some(429), Some("cursor/x")).is_none());
        assert!(detect("All credentials for model x are cooling down (reset after 2m)", Some(429), Some("cursor/x")).is_some());
        let t = detect("Cursor stream failed: resource_exhausted", None, Some("cursor/x")).unwrap();
        assert!(t.kind == "rate_limit" && t.until.is_none());
    }

    #[test]
    fn bothub_upstream_refusal_is_model_scoped() {
        let text = "Failed to authenticate. API Error: 403 Insufficient account balance";
        assert!(crate::exhaustion::detect(text, None, Some("bothub/claude-opus-5.5")).is_none(), "не наша учётка");
        let t = detect(text, None, Some("bothub/claude-opus-5.5")).expect("повод");
        assert_eq!((t.kind.as_str(), t.provider.as_str()), (MODEL_LIMIT, "bothub"));
        assert_eq!(headline(&t), "Модель недоступна у провайдера BotHub");
        // NOT_ENOUGH_TOKENS — исчерпание учётки (его ловит `exhaustion`), не отказ модели.
        assert!(detect("NOT_ENOUGH_TOKENS: Balance is below zero", None, Some("bothub/x")).is_none());
    }

    #[test]
    fn model_unavailable_errors() {
        for (text, status) in [
            ("API Error: 400 {\"error\":{\"message\":\"model gpt-9 is not supported\"}}", Some(400)),
            ("API Error: 404 {\"type\":\"error\",\"error\":{\"type\":\"not_found_error\",\"message\":\"model: claude-x\"}}", Some(404)),
            ("model_not_found: The model `o9` does not exist", None),
            ("unknown model cursor/foo", None),
        ] {
            let t = detect(text, status, Some("cursor/foo")).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(t.kind, "model_unavailable", "{text}");
        }
        // Картинки и ошибки инструментов — не повод.
        assert!(detect("cursor: image input is not supported for this model", Some(400), None).is_none());
        assert!(detect("Error: file not found", None, None).is_none());
        assert!(detect("Stream idle timeout - partial response received", None, None).is_none());
    }

    #[test]
    fn retries() {
        assert!(on_retry(Some(502), "server_error", 2, 3, Some("opus")).is_none());
        let t = on_retry(Some(502), "server_error", 3, 3, Some("bothub/gpt-5")).unwrap();
        assert_eq!((t.kind.as_str(), t.provider.as_str()), ("server_errors", "bothub"));
        assert_eq!(on_retry(Some(429), "rate_limit", 4, 3, None).unwrap().kind, "rate_limit");
        assert!(on_retry(Some(400), "invalid_request", 9, 3, None).is_none());
        assert!(on_retry(Some(500), "server_error", 9, 0, None).is_none());
    }

    #[test]
    fn exhausted_with_reset() {
        let e = crate::exhaustion::detect("Claude AI usage limit reached|4102444800", None, None).unwrap();
        let t = from_exhausted(&e);
        assert_eq!(t.kind, "exhausted");
        assert_eq!(t.until.as_deref(), Some("2100-01-01T00:00:00Z"));
        assert_eq!(headline(&t), "Claude недоступен (квота исчерпана)");
    }
}
