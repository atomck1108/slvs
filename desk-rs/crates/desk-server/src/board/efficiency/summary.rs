//! Разбор сессий для «Статистики»: кэш транскриптов, поправки стоимости, усиленные подсказки по моделям.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

use crate::Desk;

use super::parse::parse;
use super::stats::{analyze, with_route};
use super::{Analysis, Response, Stats};

/// Усиленные подсказки по моделям: `{ "шаблон": "текст" }`; действует с нового запуска сессии.
pub const OVERRIDES_KEY: &str = "efficiencyPromptOverrides";

// ---------- сводка для «Статистики» ----------

type Cached = (u64, std::time::SystemTime, Arc<Vec<Response>>);

/// Разобранные транскрипты (по размеру и времени файла).
fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static C: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn load(path: &Path) -> Option<Arc<Vec<Response>>> {
    let meta = std::fs::metadata(path).ok()?;
    let (len, mtime) = (meta.len(), meta.modified().ok()?);
    if let Some((l, m, rs)) = cache().lock().unwrap().get(path) {
        if *l == len && *m == mtime {
            return Some(rs.clone());
        }
    }
    let rs = Arc::new(parse(&std::fs::read_to_string(path).ok()?));
    cache().lock().unwrap().insert(path.to_path_buf(), (len, mtime, rs.clone()));
    Some(rs)
}

/// Сессия CLI: sdk id, папка, маршрут модели (`bothub`, `cursor`).
pub type Sess = (String, Option<String>, Option<String>);

/// Разбор сессий с ответами не раньше `since` (ISO, UTC).
pub fn analyze_sessions(sessions: &[Sess], since: &str, prices: Option<&super::super::prices::CostSettings>) -> Analysis {
    let dir = desk_claude::history::claude_config_dir();
    let mut out = Analysis::default();
    let mut seen = HashSet::new();
    for (sdk, cwd, route) in sessions {
        if !seen.insert(sdk.clone()) {
            continue;
        }
        let Some(rs) = desk_claude::history::find_transcript(&dir, sdk, cwd.as_deref()).and_then(|p| load(&p)) else { continue };
        let from = rs.iter().position(|r| r.ts.as_str() >= since).unwrap_or(rs.len());
        out.merge(&analyze(&with_route(&rs[from..], route.as_deref()), prices));
    }
    out
}

pub(super) fn route(model: Option<&str>) -> Option<String> {
    crate::models::route_of(model?).map(str::to_string)
}

pub(in super::super) fn task_sessions(desk: &Desk, pid: &str, t: &super::super::store::Task) -> Vec<Sess> {
    let cur = route(t.failover_model.as_deref().or(t.launched_model.as_deref()));
    let mut out: Vec<Sess> = t.sdk_session_id.iter().map(|s| (s.clone(), t.worktree.clone(), cur.clone())).collect();
    for s in desk.claude().stored_sessions(pid, Some(&super::super::session::task_key(&t.id))) {
        out.push((s.sdk_session_id, s.cwd.or_else(|| t.worktree.clone()), None));
    }
    out
}

/// Ключ модели для поправки: с маршрутом (`bothub/…` и подписка Claude — разные цены).
fn factor_key(model: &str) -> String {
    model.trim().to_lowercase()
}

/// Поправка на настоящую стоимость (BotHub): по модели — настоящая / по таблице цен.
pub fn real_factors(recs: &[super::super::metrics::Rec], prices: &super::super::prices::CostSettings) -> HashMap<String, f64> {
    let mut sums: HashMap<String, (f64, f64)> = HashMap::new();
    for r in recs {
        let super::super::metrics::Ev::Turn(t) = &r.ev else { continue };
        let Some(real) = t.real_cost else { continue };
        let Some((p, _)) = prices.resolve(&t.model) else { continue };
        let e = sums.entry(factor_key(&t.model)).or_default();
        e.0 += real;
        e.1 += p.cost(t);
    }
    sums.into_iter().filter(|(_, (_, t))| *t > 0.0).map(|(m, (r, t))| (m, r / t)).collect()
}

/// Применить поправки к моделям разбора и пересчитать итог.
pub fn apply_factors(a: &mut Analysis, f: &HashMap<String, f64>) {
    if f.is_empty() {
        return;
    }
    let mut total = Stats::default();
    for (m, s) in a.models.iter_mut() {
        if let Some(k) = f.get(&factor_key(m)) {
            s.scale_cost(*k);
        }
        total.add(s);
    }
    a.total = total;
}

/// Усиленная подсказка для модели в системный промпт (`efficiencyPromptOverrides` проекта:
/// `{ "шаблон модели": "текст" }`, шаблон — как в «Ценах моделей», со `*`).
pub fn prompt_override(entry: &Value, model: Option<&str>) -> Option<String> {
    let m = super::super::prices::normalize(model?);
    let map = entry[OVERRIDES_KEY].as_object()?;
    map.iter()
        .filter(|(k, v)| {
            let k = k.trim().to_lowercase();
            v.as_str().is_some_and(|t| !t.trim().is_empty()) && (super::super::prices::normalize(&k) == m || (k.contains('*') && super::super::prices::glob(&k, &m)))
        })
        .max_by_key(|(k, _)| k.chars().filter(|c| *c != '*').count())
        .and_then(|(_, v)| v.as_str())
        .map(|t| t.trim().to_string())
}

/// Дописать к системному промпту куратора или агента усиленную подсказку его модели (если задана).
pub fn apply_prompt(desk: &Desk, pid: &str, setup: &mut crate::claude_api::SessionSetup, model: Option<&str>) {
    if let Some(t) = super::super::tuning::entry(desk, pid).and_then(|e| prompt_override(&e, model)) {
        setup.append = format!("{}\nCall economy for this model: {t}", setup.append);
    }
}
