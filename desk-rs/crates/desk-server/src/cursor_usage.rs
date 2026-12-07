//! Токены моделей Cursor (`cursor/*` через CLIProxy).
//!
//! Цены Cursor не возвращает, у подписки — месячная квота, поэтому считаются только токены.
//! Прослойка не нужна: Claude Code сам сообщает `usage` каждого хода, `desk-claude` складывает их
//! ([`crate::claude_api::ClaudeHost::turn_usage`]), а здесь ходы моделей `cursor/*` пишутся в
//! `DATA_DIR/usage/cursor-YYYY-MM.jsonl`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path as FsPath;

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Datelike, FixedOffset, Offset, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::AppState;
use crate::bothub_usage::{parse_ts, Stamped, UsageStore};
use crate::claude_api::TurnTokens;
use crate::projects::list_projects;
use crate::util::{iso, iso_now};

/// Ключ `cursor` в `desk.config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorConfig {
    /// Префикс моделей Cursor в CLIProxy.
    pub model_prefix: String,
    /// Месячная квота в токенах (все токены хода: вход, кэш и выход); `None` — без полосы.
    pub monthly_tokens: Option<u64>,
}

impl Default for CursorConfig {
    fn default() -> Self {
        CursorConfig { model_prefix: "cursor/".into(), monthly_tokens: None }
    }
}

impl CursorConfig {
    pub fn from_config(v: &Value) -> CursorConfig {
        let d = CursorConfig::default();
        CursorConfig {
            model_prefix: v.get("modelPrefix").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).unwrap_or(d.model_prefix),
            monthly_tokens: v.get("monthlyTokens").and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0).map(|n| n.round() as u64),
        }
    }

    pub fn is_cursor_model(&self, model: Option<&str>) -> bool {
        let p = self.model_prefix.to_lowercase();
        !p.is_empty() && model.is_some_and(|m| m.to_lowercase().starts_with(&p))
    }
}

/// Один ход модели Cursor — строка `cursor-YYYY-MM.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CursorRecord {
    pub ts: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub session: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_session: Option<String>,
    pub project: String,
    /// id элемента `result` хода в ленте.
    pub result_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
}

impl CursorRecord {
    pub fn total(&self) -> u64 {
        self.input_tokens + self.output_tokens + self.cache_read_tokens + self.cache_creation_tokens
    }
}

impl Stamped for CursorRecord {
    fn ts(&self) -> &str {
        &self.ts
    }
}

pub struct Cursor {
    pub config: CursorConfig,
    pub store: UsageStore<CursorRecord>,
}

impl Cursor {
    pub fn new(config: CursorConfig, data_dir: &FsPath) -> Cursor {
        Cursor { config, store: UsageStore::new(data_dir.join("usage"), "cursor") }
    }

    /// Записать ход, если модель — Cursor. Возвращает id сессии панели записанного хода.
    pub fn record_turn(&self, t: TurnTokens) -> Option<String> {
        if !self.config.is_cursor_model(t.model.as_deref()) {
            return None;
        }
        let record = CursorRecord {
            ts: iso_now(),
            model: t.model,
            session: t.session_id.clone(),
            sdk_session: t.sdk_session_id,
            project: t.project_id,
            result_id: t.result_id,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cache_read_tokens: t.cache_read_tokens,
            cache_creation_tokens: t.cache_creation_tokens,
        };
        if let Err(e) = self.store.append(record) {
            tracing::error!("Токены Cursor не записаны в {}: {e}", self.store.dir().display());
        }
        Some(t.session_id)
    }
}

// ---------- сводка ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenTotals {
    pub turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub total_tokens: u64,
}

impl TokenTotals {
    fn add(&mut self, r: &CursorRecord) {
        self.turns += 1;
        self.input_tokens += r.input_tokens;
        self.output_tokens += r.output_tokens;
        self.cache_read_tokens += r.cache_read_tokens;
        self.cache_creation_tokens += r.cache_creation_tokens;
        self.total_tokens += r.total();
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenGroup {
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub totals: TokenTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorSummary {
    pub model_prefix: String,
    /// Календарный месяц (квота Cursor сбрасывается помесячно).
    pub month: TokenTotals,
    pub month_start: String,
    pub month_end: String,
    pub today: TokenTotals,
    pub week: TokenTotals,
    pub by_project: Vec<TokenGroup>,
    pub by_model: Vec<TokenGroup>,
    pub recent: Vec<CursorRecord>,
    /// Квота из конфига (`cursor.monthlyTokens`).
    pub monthly_tokens: Option<u64>,
    pub data_dir: String,
}

/// Начало календарного месяца `now` и следующего — в поясе `tz`.
fn month_bounds(now: DateTime<Utc>, tz: FixedOffset) -> (DateTime<Utc>, DateTime<Utc>) {
    let local = now.with_timezone(&tz);
    let start = tz.with_ymd_and_hms(local.year(), local.month(), 1, 0, 0, 0).single().map(|t| t.with_timezone(&Utc)).unwrap_or(now);
    let (y, m) = if local.month() == 12 { (local.year() + 1, 1) } else { (local.year(), local.month() + 1) };
    let end = tz.with_ymd_and_hms(y, m, 1, 0, 0, 0).single().map(|t| t.with_timezone(&Utc)).unwrap_or(now);
    (start, end)
}

fn groups(map: BTreeMap<String, TokenTotals>, label: impl Fn(&str) -> String) -> Vec<TokenGroup> {
    let mut out: Vec<TokenGroup> = map.into_iter().map(|(key, totals)| TokenGroup { label: label(&key), key, totals }).collect();
    out.sort_by(|a, b| b.totals.total_tokens.cmp(&a.totals.total_tokens).then(a.key.cmp(&b.key)));
    out
}

pub fn summarize(records: &[CursorRecord], now: DateTime<Utc>, tz: FixedOffset, names: &HashMap<String, String>, cfg: &CursorConfig) -> CursorSummary {
    let (start, end) = month_bounds(now, tz);
    let today = now.with_timezone(&tz).date_naive();
    let week = now - chrono::Duration::days(7);
    let (mut m, mut t, mut w) = (TokenTotals::default(), TokenTotals::default(), TokenTotals::default());
    let mut by_project: BTreeMap<String, TokenTotals> = BTreeMap::new();
    let mut by_model: BTreeMap<String, TokenTotals> = BTreeMap::new();
    for r in records {
        let Some(ts) = parse_ts(&r.ts) else { continue };
        if ts > now {
            continue;
        }
        if ts > week {
            w.add(r);
        }
        if ts.with_timezone(&tz).date_naive() == today {
            t.add(r);
        }
        if ts >= start {
            m.add(r);
            by_project.entry(r.project.clone()).or_default().add(r);
            by_model.entry(r.model.clone().unwrap_or_default()).or_default().add(r);
        }
    }
    CursorSummary {
        model_prefix: cfg.model_prefix.clone(),
        month: m,
        month_start: iso(start),
        month_end: iso(end),
        today: t,
        week: w,
        by_project: groups(by_project, |k| names.get(k).cloned().unwrap_or_else(|| k.to_string())),
        by_model: groups(by_model, |k| if k.is_empty() { "без модели".into() } else { k.to_string() }),
        recent: records.iter().rev().take(20).cloned().collect(),
        monthly_tokens: cfg.monthly_tokens,
        data_dir: String::new(),
    }
}

/// `GET /api/cursor/usage` — карточка Cursor на странице «Лимиты».
pub async fn usage_route(State(desk): State<AppState>) -> Response {
    let names: HashMap<String, String> = list_projects(&desk.config(), &HashMap::new()).into_iter().map(|p| (p.id, p.name)).collect();
    let tz = chrono::Local::now().offset().fix();
    let mut s = summarize(&desk.cursor.store.records(), Utc::now(), tz, &names, &desk.cursor.config);
    s.data_dir = desk.cursor.store.dir().to_string_lossy().into_owned();
    Json(s).into_response()
}

/// `GET /api/usage/session?ids=<id панели>,<sdkSessionId>` — запросы BotHub и ходы Cursor
/// сессии (расход ходов в чате).
pub async fn session_route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let ids: Vec<&str> = q.get("ids").map(|s| s.split(',').map(str::trim).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
    let has = |id: Option<&str>| id.is_some_and(|s| ids.contains(&s));
    let (bothub, cursor) = if ids.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        (
            desk.bothub.store.records().into_iter().filter(|r| has(r.session.as_deref()) || has(r.sdk_session.as_deref())).collect(),
            desk.cursor.store.records().into_iter().filter(|r| has(Some(&r.session)) || has(r.sdk_session.as_deref())).collect::<Vec<_>>(),
        )
    };
    let b = &desk.bothub.config;
    Json(json!({
        "bothub": { "records": bothub, "costLabel": b.cost_label, "capsLabel": b.caps_label, "modelPrefix": b.model_prefix },
        "cursor": { "records": cursor, "modelPrefix": desk.cursor.config.model_prefix },
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ts: &str, project: &str, model: &str, tokens: u64) -> CursorRecord {
        CursorRecord {
            ts: ts.into(),
            model: Some(model.into()),
            session: "s".into(),
            project: project.into(),
            result_id: "r".into(),
            input_tokens: tokens,
            output_tokens: 1,
            ..Default::default()
        }
    }

    #[test]
    fn config_and_models() {
        let c = CursorConfig::from_config(&Value::Null);
        assert_eq!(c, CursorConfig::default());
        let c = CursorConfig::from_config(&serde_json::json!({"monthlyTokens": 5e6, "modelPrefix": "cur:"}));
        assert_eq!((c.monthly_tokens, c.model_prefix.as_str()), (Some(5_000_000), "cur:"));
        assert!(CursorConfig::default().is_cursor_model(Some("Cursor/claude-4-sonnet")));
        assert!(!CursorConfig::default().is_cursor_model(Some("bothub/gpt-5")));
    }

    #[test]
    fn records_only_cursor_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let c = Cursor::new(CursorConfig::default(), tmp.path());
        let turn = |model: &str| TurnTokens {
            session_id: "s1".into(),
            sdk_session_id: Some("sdk1".into()),
            project_id: "mega".into(),
            model: Some(model.into()),
            result_id: "res1".into(),
            input_tokens: 10,
            output_tokens: 20,
            cache_read_tokens: 300,
            cache_creation_tokens: 4,
            ..TurnTokens::default()
        };
        assert_eq!(c.record_turn(turn("opus")), None);
        assert_eq!(c.record_turn(turn("cursor/gpt-5")).as_deref(), Some("s1"));
        let file = tmp.path().join("usage").join(format!("cursor-{}.jsonl", Utc::now().format("%Y-%m")));
        let line: Value = serde_json::from_str(std::fs::read_to_string(file).unwrap().trim()).unwrap();
        assert_eq!(line["resultId"], "res1");
        assert_eq!(line["cacheReadTokens"], 300);
        assert_eq!(c.store.records()[0].total(), 334);
    }

    #[test]
    fn summary_by_calendar_month() {
        let tz = FixedOffset::east_opt(3 * 3600).unwrap();
        let now: DateTime<Utc> = "2026-11-03T10:00:00Z".parse().unwrap();
        let records = vec![
            rec("2026-10-31T20:59:00.000Z", "mega", "cursor/a", 100), // 23:59 31 октября по UTC+3
            rec("2026-10-31T21:00:00.000Z", "mega", "cursor/a", 10),  // 00:00 1 ноября
            rec("2026-11-02T12:00:00.000Z", "kiosk", "cursor/b", 1000),
            rec("2026-11-03T09:00:00.000Z", "mega", "cursor/b", 5),
        ];
        let names = HashMap::from([("mega".to_string(), "Gearsmiths".to_string())]);
        let cfg = CursorConfig { monthly_tokens: Some(2000), ..Default::default() };
        let s = summarize(&records, now, tz, &names, &cfg);
        assert_eq!(s.month_start, "2026-10-31T21:00:00.000Z");
        assert_eq!(s.month_end, "2026-11-30T21:00:00.000Z");
        assert_eq!((s.month.turns, s.month.total_tokens), (3, 1018));
        assert_eq!((s.week.turns, s.today.turns, s.today.total_tokens), (4, 1, 6));
        let p: Vec<(&str, &str, u64)> = s.by_project.iter().map(|g| (g.key.as_str(), g.label.as_str(), g.totals.total_tokens)).collect();
        assert_eq!(p, [("kiosk", "kiosk", 1001), ("mega", "Gearsmiths", 17)]);
        assert_eq!(s.by_model[0].key, "cursor/b");
        assert_eq!(s.monthly_tokens, Some(2000));
        assert_eq!(s.recent[0].input_tokens, 5);
        // Декабрь → январь следующего года.
        let (a, b) = month_bounds("2026-12-15T00:00:00Z".parse().unwrap(), FixedOffset::east_opt(0).unwrap());
        assert_eq!((iso(a).as_str(), iso(b).as_str()), ("2026-12-01T00:00:00.000Z", "2027-01-01T00:00:00.000Z"));
    }
}
