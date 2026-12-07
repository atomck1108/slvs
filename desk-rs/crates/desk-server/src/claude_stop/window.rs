//! Окна лимитов учётки: порог, подписи, время сброса.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::types::LimitAccount;
pub(super) use crate::util::iso;

/// Учётка подписки Claude в CLIProxy.
pub fn is_claude_account(a: &LimitAccount) -> bool {
    matches!(a.provider.to_ascii_lowercase().as_str(), "claude" | "anthropic")
}

/// Ход этой модели платится подпиской Claude — его касается остановка на 95 % (см.
/// `models::is_claude_subscription`: `bothub/claude-…` и `cursor/claude-…` — не подписка).
pub use crate::models::is_claude_subscription;

/// Подпись окна: `5h` — «5 ч», `7d` — «неделя», `7d_opus` — «неделя Opus».
pub fn window_label(key: &str) -> String {
    match key {
        "5h" => "5 ч".into(),
        "7d" => "неделя".into(),
        k => match k.split_once('_') {
            Some(("7d", model)) => {
                let mut c = model.chars();
                let model = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
                format!("неделя {model}")
            }
            _ => k.to_string(),
        },
    }
}

/// Окно, которое дошло до порога.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub window: String,
    pub label: String,
    pub percent: f64,
    pub reset_at: Option<String>,
}

pub(super) fn parse_time(s: Option<&str>) -> Option<DateTime<Utc>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|t| t.with_timezone(&Utc))
}

/// Окно: ключ, загрузка, статус, сброс.
type WindowRow<'a> = (String, Option<f64>, Option<&'a str>, Option<&'a str>);

/// Окна учётки на пороге или выше. Окно, чей сброс уже прошёл, не считается: цифры в CLIProxy
/// остаются от последнего ответа и после сброса. Окно без времени сброса считается, только если
/// данные свежее `fresh_since` (если оно задано).
pub fn hits(a: &LimitAccount, stop_at: u32, now: DateTime<Utc>, fresh_since: Option<DateTime<Utc>>) -> Vec<Hit> {
    let observed = parse_time(a.observed_at.as_deref());
    let mut windows: Vec<WindowRow> = vec![
        ("5h".into(), a.five_hour.utilization, a.five_hour.status.as_deref(), a.five_hour.reset_at.as_deref()),
        ("7d".into(), a.seven_day.utilization, a.seven_day.status.as_deref(), a.seven_day.reset_at.as_deref()),
    ];
    for w in &a.other_windows {
        windows.push((w.key.clone(), w.utilization, w.status.as_deref(), w.reset_at.as_deref()));
    }
    let mut out = Vec::new();
    for (key, util, status, reset) in windows {
        let reset_t = parse_time(reset);
        match reset_t {
            Some(r) if r <= now => continue,
            None if fresh_since.is_some_and(|f| observed.is_none_or(|o| o <= f)) => continue,
            _ => {}
        }
        let percent = match (util, status) {
            (Some(u), _) => u * 100.0,
            (None, Some(s)) if s.eq_ignore_ascii_case("rejected") => 100.0,
            _ => continue,
        };
        if percent + 1e-9 >= stop_at as f64 {
            out.push(Hit { label: window_label(&key), window: key, percent, reset_at: reset_t.map(iso) });
        }
    }
    out.sort_by(|a, b| b.percent.total_cmp(&a.percent));
    out
}

/// Когда учётка снова свободна: самый поздний сброс среди окон на пороге; без времени сброса — через час
/// (тогда учётка включится и цифры обновятся следующим ответом).
pub fn resume_at(hits: &[Hit], now: DateTime<Utc>) -> DateTime<Utc> {
    let resets: Vec<DateTime<Utc>> = hits.iter().filter_map(|h| parse_time(h.reset_at.as_deref())).collect();
    let latest = resets.iter().max().copied().unwrap_or(now);
    if resets.len() < hits.len() || resets.is_empty() {
        latest.max(now + chrono::Duration::hours(1))
    } else {
        latest
    }
}
