//! Лимиты подписок из управляющего API CLIProxy — порт `limits.ts`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cliproxy::{cliproxy_target, management_key};
use crate::config::Env;
use crate::types::{Cooldown, LimitAccount, LimitWindow, LimitsInfo, NamedLimitWindow, Overage, RecentBucket};
use crate::claude_stop::StopState;
use crate::util::{iso_from_millis, now_millis, TtlCache};

#[derive(Debug, Deserialize, Default)]
pub struct RawCooldown {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    until: Option<String>,
    #[serde(default)]
    cooldown_until: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub struct RawQuota {
    #[serde(default)]
    observed_at: Option<String>,
    #[serde(default)]
    signals: Option<HashMap<String, String>>,
}

#[derive(Debug, Deserialize, Default)]
pub struct RawFile {
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    disabled: Option<bool>,
    #[serde(default)]
    failed: Option<i64>,
    #[serde(default)]
    cooldowns: Option<Vec<RawCooldown>>,
    #[serde(default)]
    quota: Option<RawQuota>,
    #[serde(default)]
    recent_requests: Option<Vec<RecentBucket>>,
    /// Те же сигналы по моделям (CLIProxy: `model_quotas`).
    #[serde(default)]
    model_quotas: Option<HashMap<String, RawQuota>>,
}

fn num(v: Option<&String>) -> Option<f64> {
    let v = v?;
    if v.is_empty() {
        return None;
    }
    v.trim().parse::<f64>().ok().filter(|n| !n.is_nan())
}

fn window(s: &HashMap<String, String>, prefix: &str) -> LimitWindow {
    let key = |k: &str| format!("Anthropic-Ratelimit-Unified-{prefix}-{k}");
    LimitWindow {
        utilization: num(s.get(&key("Utilization"))),
        status: s.get(&key("Status")).cloned(),
        reset_at: num(s.get(&key("Reset"))).map(|n| iso_from_millis((n * 1000.0) as i64)),
    }
}

const PREFIX: &str = "Anthropic-Ratelimit-Unified-";
const SUFFIX: &str = "-Utilization";

/// Окна, кроме 5 ч и недели: `Anthropic-Ratelimit-Unified-<окно>-Utilization` в сигналах учётки и её
/// моделей. Одно окно из нескольких источников — с наибольшей загрузкой.
fn other_windows<'a>(sources: impl Iterator<Item = &'a HashMap<String, String>>) -> Vec<NamedLimitWindow> {
    let mut out: Vec<NamedLimitWindow> = Vec::new();
    for s in sources {
        for k in s.keys() {
            let Some(key) = k.strip_prefix(PREFIX).and_then(|r| r.strip_suffix(SUFFIX)) else { continue };
            if key.eq_ignore_ascii_case("5h") || key.eq_ignore_ascii_case("7d") || key.is_empty() {
                continue;
            }
            let w = window(s, key);
            let next = NamedLimitWindow { key: key.to_ascii_lowercase(), utilization: w.utilization, status: w.status, reset_at: w.reset_at };
            match out.iter_mut().find(|o| o.key == next.key) {
                Some(o) if o.utilization.unwrap_or(0.0) < next.utilization.unwrap_or(0.0) => *o = next,
                Some(_) => {}
                None => out.push(next),
            }
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.clone().filter(|x| !x.is_empty())
}

pub fn account(f: RawFile) -> LimitAccount {
    let quota = f.quota.unwrap_or_default();
    let s = quota.signals.unwrap_or_default();
    let model_signals: Vec<HashMap<String, String>> = f.model_quotas.unwrap_or_default().into_values().filter_map(|q| q.signals).collect();
    let other_windows = other_windows(std::iter::once(&s).chain(model_signals.iter()));
    let recent = f.recent_requests.unwrap_or_default();
    let skip = recent.len().saturating_sub(6);
    LimitAccount {
        label: non_empty(&f.label).or(non_empty(&f.email)).unwrap_or(f.id.clone()),
        id: f.id,
        provider: f.provider.unwrap_or_else(|| "claude".into()),
        disabled: f.disabled.unwrap_or(false),
        failed: f.failed.unwrap_or(0),
        cooldowns: f
            .cooldowns
            .unwrap_or_default()
            .into_iter()
            .map(|c| Cooldown { model: c.model, until: c.until.or(c.cooldown_until) })
            .collect(),
        status: s.get("Anthropic-Ratelimit-Unified-Status").cloned(),
        representative: s.get("Anthropic-Ratelimit-Unified-Representative-Claim").cloned(),
        five_hour: window(&s, "5h"),
        seven_day: window(&s, "7d"),
        other_windows,
        overage: Overage {
            status: s.get("Anthropic-Ratelimit-Unified-Overage-Status").cloned(),
            reason: s.get("Anthropic-Ratelimit-Unified-Overage-Disabled-Reason").cloned(),
        },
        observed_at: quota.observed_at,
        recent: recent.into_iter().skip(skip).collect(),
        stale: false,
    }
}

fn failed(error: String) -> LimitsInfo {
    LimitsInfo { ok: false, error: Some(error), observed_at: None, accounts: vec![] }
}

/// Есть ли у учётки живые цифры лимитов (CLIProxy присылает их с ответами модели и забывает при перезапуске).
pub fn has_data(a: &LimitAccount) -> bool {
    a.five_hour.utilization.is_some() || a.seven_day.utilization.is_some() || !a.other_windows.is_empty() || a.status.is_some()
}

/// Последние цифры лимитов учётки, пока они были живыми.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LastKnown {
    observed_at: Option<String>,
    status: Option<String>,
    representative: Option<String>,
    five_hour: LimitWindow,
    seven_day: LimitWindow,
    #[serde(default)]
    other_windows: Vec<NamedLimitWindow>,
    overage: Overage,
}

impl LastKnown {
    fn of(a: &LimitAccount) -> LastKnown {
        LastKnown {
            observed_at: a.observed_at.clone(),
            status: a.status.clone(),
            representative: a.representative.clone(),
            five_hour: a.five_hour.clone(),
            seven_day: a.seven_day.clone(),
            other_windows: a.other_windows.clone(),
            overage: a.overage.clone(),
        }
    }

    fn apply(&self, a: &mut LimitAccount) {
        a.status = self.status.clone();
        a.representative = self.representative.clone();
        a.five_hour = self.five_hour.clone();
        a.seven_day = self.seven_day.clone();
        a.other_windows = self.other_windows.clone();
        a.overage = self.overage.clone();
        a.observed_at = self.observed_at.clone();
        a.stale = true;
    }
}

/// Цифры из записи об остановке Claude: окна, что дошли до порога (`5h`, `7d`, `7d_opus`), и когда.
fn from_stop(stop: &StopState, id: &str) -> Option<LastKnown> {
    let rec = stop.accounts.get(id)?;
    let mut k = LastKnown {
        observed_at: Some(rec.stopped_at.clone()),
        status: None,
        representative: None,
        five_hour: LimitWindow { utilization: None, status: None, reset_at: None },
        seven_day: LimitWindow { utilization: None, status: None, reset_at: None },
        other_windows: vec![],
        overage: Overage { status: None, reason: None },
    };
    for h in &rec.hits {
        let w = LimitWindow { utilization: Some(h.percent / 100.0), status: None, reset_at: h.reset_at.clone() };
        match h.window.to_ascii_lowercase().as_str() {
            "5h" => k.five_hour = w,
            "7d" => k.seven_day = w,
            other => k.other_windows.push(NamedLimitWindow { key: other.into(), utilization: w.utilization, status: None, reset_at: w.reset_at }),
        }
    }
    (!rec.hits.is_empty()).then_some(k)
}

pub struct Limits {
    cache: TtlCache<LimitsInfo>,
    http: reqwest::Client,
    /// Последние живые цифры по учёткам (файл `limits-last.json`): после перезапуска CLIProxy их нет.
    last: Mutex<BTreeMap<String, LastKnown>>,
    file: Option<PathBuf>,
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}

impl Limits {
    pub fn new() -> Limits {
        Limits { cache: TtlCache::new(Duration::from_secs(20)), http: reqwest::Client::new(), last: Mutex::new(BTreeMap::new()), file: None }
    }

    pub fn load(data_dir: &Path) -> Limits {
        let file = data_dir.join("limits-last.json");
        let last = crate::util::read_json(&file).unwrap_or_default();
        Limits { last: Mutex::new(last), file: Some(file), ..Limits::new() }
    }

    /// Запомнить живые цифры (пишет файл, только если они изменились).
    fn remember(&self, info: &LimitsInfo) {
        if !info.ok {
            return;
        }
        let mut last = self.last.lock().unwrap();
        let mut changed = false;
        for a in info.accounts.iter().filter(|a| has_data(a)) {
            let mut k = LastKnown::of(a);
            if k.observed_at.is_none() {
                // Прокси время не прислал: прежнее, пока цифры те же, иначе — сейчас.
                let same = last.get(&a.id).filter(|c| LastKnown { observed_at: None, ..(*c).clone() } == k);
                k.observed_at = same.and_then(|c| c.observed_at.clone()).or_else(|| Some(iso_from_millis(now_millis())));
            }
            if last.get(&a.id) != Some(&k) {
                last.insert(a.id.clone(), k);
                changed = true;
            }
        }
        if changed {
            if let Some(f) = &self.file {
                let _ = crate::util::write_json_private(f, &*last);
            }
        }
    }

    /// Учёткам без живых цифр — последние известные: запомненные, иначе из записи об остановке (`stale`).
    pub fn with_last_known(&self, mut info: LimitsInfo, stop: &StopState) -> LimitsInfo {
        let last = self.last.lock().unwrap();
        for a in info.accounts.iter_mut().filter(|a| !has_data(a)) {
            if let Some(k) = last.get(&a.id).cloned().or_else(|| from_stop(stop, &a.id)) {
                k.apply(a);
            }
        }
        info
    }

    pub async fn get(&self, env: Arc<dyn Env + Send + Sync>, fresh: bool) -> anyhow::Result<LimitsInfo> {
        let info = self.fetch(env, fresh).await?;
        self.remember(&info);
        Ok(info)
    }

    async fn fetch(&self, env: Arc<dyn Env + Send + Sync>, fresh: bool) -> anyhow::Result<LimitsInfo> {
        let http = self.http.clone();
        self.cache
            .get(
                "limits",
                || async move {
                    let Some(key) = management_key(&*env) else {
                        return Ok(failed("Нет CLIPROXY_MANAGEMENT_KEY в keys.env".into()));
                    };
                    let result: anyhow::Result<LimitsInfo> = async {
                        let target = cliproxy_target(&*env)?;
                        let res = http
                            .get(format!("{}/v0/management/auth-files", target.base_url))
                            .bearer_auth(key)
                            .timeout(Duration::from_secs(5))
                            .send()
                            .await?;
                        if !res.status().is_success() {
                            return Ok(failed(format!("CLIProxy ответил {}", res.status().as_u16())));
                        }
                        #[derive(Deserialize)]
                        struct Data {
                            #[serde(default)]
                            files: Option<Vec<RawFile>>,
                            #[serde(default)]
                            observed_at: Option<String>,
                        }
                        let data: Data = res.json().await?;
                        Ok(LimitsInfo {
                            ok: true,
                            error: None,
                            observed_at: data.observed_at,
                            accounts: data.files.unwrap_or_default().into_iter().map(account).collect(),
                        })
                    }
                    .await;
                    Ok(result.unwrap_or_else(|e| failed(format!("CLIProxy недоступен: {e:#}"))))
                },
                fresh,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_account() {
        let raw: RawFile = serde_json::from_value(serde_json::json!({
            "id": "a.json", "email": "x@y", "cooldowns": [{"model": "m", "cooldown_until": "t"}],
            "quota": {"observed_at": "o", "signals": {
                "Anthropic-Ratelimit-Unified-5h-Utilization": "0.42",
                "Anthropic-Ratelimit-Unified-5h-Reset": "1700000000",
                "Anthropic-Ratelimit-Unified-Status": "allowed"
            }},
            "recent_requests": [{"time":"1","success":1,"failed":0},{"time":"2","success":1,"failed":0},{"time":"3","success":1,"failed":0},{"time":"4","success":1,"failed":0},{"time":"5","success":1,"failed":0},{"time":"6","success":1,"failed":0},{"time":"7","success":2,"failed":1}]
        })).unwrap();
        let a = account(raw);
        assert_eq!(a.label, "x@y");
        assert_eq!(a.five_hour.utilization, Some(0.42));
        assert_eq!(a.five_hour.reset_at.as_deref(), Some("2023-11-14T22:13:20.000Z"));
        assert_eq!(a.seven_day.utilization, None);
        assert_eq!(a.cooldowns[0].until.as_deref(), Some("t"));
        assert_eq!(a.recent.len(), 6);
        assert_eq!(a.recent[0].time, "2");
        assert!(a.other_windows.is_empty());
    }

    #[test]
    fn parses_per_model_weekly_windows() {
        let raw: RawFile = serde_json::from_value(serde_json::json!({
            "id": "c.json",
            "quota": {"signals": {
                "Anthropic-Ratelimit-Unified-7d_opus-Utilization": "0.5",
                "Anthropic-Ratelimit-Unified-7d_opus-Reset": "1700000000"
            }},
            "model_quotas": {"claude-opus-4-5": {"signals": {
                "Anthropic-Ratelimit-Unified-7d_opus-Utilization": "0.97",
                "Anthropic-Ratelimit-Unified-7d_sonnet-Utilization": "0.1"
            }}}
        }))
        .unwrap();
        let a = account(raw);
        let keys: Vec<_> = a.other_windows.iter().map(|w| (w.key.as_str(), w.utilization)).collect();
        assert_eq!(keys, vec![("7d_opus", Some(0.97)), ("7d_sonnet", Some(0.1))]);
    }

    fn empty_account(id: &str) -> LimitAccount {
        account(serde_json::from_value(serde_json::json!({"id": id, "provider": "claude", "disabled": true, "quota": {"signals": {}}})).unwrap())
    }

    #[test]
    fn last_known_fills_empty_account_and_marks_stale() {
        let limits = Limits::new();
        let live = account(
            serde_json::from_value(serde_json::json!({
                "id": "a.json", "provider": "claude",
                "quota": {"observed_at": "2026-11-25T07:00:00Z", "signals": {
                    "Anthropic-Ratelimit-Unified-5h-Utilization": "0.95",
                    "Anthropic-Ratelimit-Unified-5h-Reset": "1700000000",
                    "Anthropic-Ratelimit-Unified-Status": "allowed"
                }}
            }))
            .unwrap(),
        );
        assert!(has_data(&live) && !live.stale);
        limits.remember(&LimitsInfo { ok: true, error: None, observed_at: None, accounts: vec![live] });
        // Прокси перезапустили: цифр нет.
        let empty = empty_account("a.json");
        assert!(!has_data(&empty));
        let out = limits.with_last_known(LimitsInfo { ok: true, error: None, observed_at: None, accounts: vec![empty] }, &StopState::default());
        let a = &out.accounts[0];
        assert!(a.stale);
        assert_eq!(a.five_hour.utilization, Some(0.95));
        assert_eq!(a.observed_at.as_deref(), Some("2026-11-25T07:00:00Z"));
        assert_eq!(a.status.as_deref(), Some("allowed"));
    }

    #[test]
    fn live_account_is_not_touched_and_remembered_time_is_kept() {
        let limits = Limits::new();
        let live = account(
            serde_json::from_value(serde_json::json!({
                "id": "b.json", "quota": {"signals": {"Anthropic-Ratelimit-Unified-5h-Utilization": "0.1"}}
            }))
            .unwrap(),
        );
        let info = LimitsInfo { ok: true, error: None, observed_at: None, accounts: vec![live] };
        limits.remember(&info);
        let first = limits.last.lock().unwrap().get("b.json").unwrap().observed_at.clone();
        assert!(first.is_some(), "прокси время не прислал — взято текущее");
        limits.remember(&info);
        assert_eq!(limits.last.lock().unwrap().get("b.json").unwrap().observed_at, first, "цифры те же — время прежнее");
        let out = limits.with_last_known(info, &StopState::default());
        assert!(!out.accounts[0].stale);
    }

    #[test]
    fn falls_back_to_stop_record_when_nothing_remembered() {
        use crate::claude_stop::{Hit, StoppedAccount};
        let mut stop = StopState::default();
        stop.accounts.insert(
            "c.json".into(),
            StoppedAccount {
                label: "c".into(),
                stopped_at: "2026-11-25T07:19:41.196Z".into(),
                hits: vec![
                    Hit { window: "5h".into(), label: "5 ч".into(), percent: 95.0, reset_at: Some("2026-11-25T09:00:00.000Z".into()) },
                    Hit { window: "7d_opus".into(), label: "неделя Opus".into(), percent: 97.0, reset_at: None },
                ],
                resume_at: "2026-11-25T09:00:00.000Z".into(),
                in_proxy: true,
                proxy_error: None,
                override_session: None,
                override_at: None,
            },
        );
        let out = Limits::new().with_last_known(LimitsInfo { ok: true, error: None, observed_at: None, accounts: vec![empty_account("c.json")] }, &stop);
        let a = &out.accounts[0];
        assert!(a.stale);
        assert_eq!(a.five_hour.utilization, Some(0.95));
        assert_eq!(a.five_hour.reset_at.as_deref(), Some("2026-11-25T09:00:00.000Z"));
        assert_eq!(a.other_windows[0].key, "7d_opus");
        assert_eq!(a.observed_at.as_deref(), Some("2026-11-25T07:19:41.196Z"));
        // Учётка без записи и без запомненного остаётся пустой.
        let out = Limits::new().with_last_known(LimitsInfo { ok: true, error: None, observed_at: None, accounts: vec![empty_account("d.json")] }, &stop);
        assert!(!out.accounts[0].stale && !has_data(&out.accounts[0]));
    }
}
