//! Агрегаты поверх свёрнутого журнала: сводка задачи, кэш, размеры, модели, проект.

use super::*;

/// Сводка одной задачи по её событиям (с кэшем промптов по сессиям).
pub fn task_stats_of(recs: &[Rec], task: &str, cache: &super::super::prices::CacheCfg, now: i64) -> TaskStats {
    let f = fold(recs, 0, now);
    let mut s = f.tasks.get(task).cloned().unwrap_or_else(|| TaskStats { id: task.into(), ..TaskStats::default() });
    s.sessions = f.session_turns.iter().filter(|((t, _), _)| t.as_deref() == Some(task)).map(|((_, sid), turns)| session_cache(sid, turns, cache)).collect();
    s
}

pub fn session_cache(sid: &str, turns: &[(u64, u64, u64)], cfg: &super::super::prices::CacheCfg) -> SessionCache {
    let sum = |ts: &[(u64, u64, u64)]| ts.iter().fold((0, 0, 0), |(a, b, c), (i, r, w)| (a + i, b + r, c + w));
    let (i, r, w) = sum(turns);
    let (ri, rr, rw) = sum(&turns[turns.len().saturating_sub(cfg.window.max(1))..]);
    let recent = cache_ratio(ri, rr, rw);
    SessionCache {
        session: sid.into(),
        turns: turns.len(),
        ratio: cache_ratio(i, r, w),
        recent,
        low: turns.len() >= cfg.min_turns && recent.is_some_and(|x| x < cfg.threshold),
    }
}

pub fn cache_warnings(f: &Folded, cfg: &super::super::prices::CacheCfg) -> Vec<CacheWarning> {
    f.session_turns
        .iter()
        .filter_map(|((task, sid), turns)| {
            let c = session_cache(sid, turns, cfg);
            if !c.low {
                return None;
            }
            let s = task.as_ref().and_then(|t| f.tasks.get(t));
            Some(CacheWarning {
                task: task.clone(),
                number: s.map_or(0, |s| s.number),
                title: s.map(|s| s.title.clone()).unwrap_or_default(),
                session: sid.clone(),
                turns: c.turns,
                ratio: c.recent.unwrap_or(0.0),
            })
        })
        .collect()
}

pub fn size_stats_of(f: &Folded) -> Vec<SizeStat> {
    let mut rows: BTreeMap<(String, String), (u64, f64)> = BTreeMap::new();
    for s in f.tasks.values().filter(|s| s.outcome.is_some() && s.tokens.turns > 0) {
        let Some(size) = &s.size else { continue };
        for model in [s.model.clone().unwrap_or_default(), String::new()] {
            let r = rows.entry((size.clone(), model)).or_default();
            r.0 += 1;
            r.1 += s.tokens.cost;
        }
    }
    rows.into_iter().map(|((size, model), (n, c))| SizeStat { size, model, tasks: n, avg_cost: c / n.max(1) as f64 }).collect()
}

pub fn model_stats_of(f: &Folded) -> Vec<ModelStat> {
    let mut rows: BTreeMap<(String, Option<String>), ModelStat> = BTreeMap::new();
    for s in f.tasks.values() {
        for (model, tok) in &s.by_model {
            for kind in std::iter::once(None).chain(s.kind.clone().map(Some)) {
                let r = rows.entry((model.clone(), kind.clone())).or_insert_with(|| ModelStat { model: model.clone(), kind, ..ModelStat::default() });
                r.tasks += 1;
                r.tokens.merge(tok);
                if let Some(o) = &s.outcome {
                    r.finished += 1;
                    if o == "done" {
                        r.done += 1;
                    }
                }
                r.returns += s.returns_by_model.get(model).map_or(0, Returns::total);
                for pm in s.by_phase_model.iter().filter(|p| &p.model == model) {
                    r.by_phase.entry(pm.phase.clone()).or_default().merge(&pm.tok);
                }
            }
        }
    }
    let mut out: Vec<ModelStat> = rows
        .into_values()
        .map(|mut r| {
            let n = r.tasks.max(1) as f64;
            r.success_rate = (r.finished > 0).then(|| r.done as f64 / r.finished as f64);
            r.avg_tokens = r.tokens.total() as f64 / n;
            r.avg_cost = r.tokens.cost / n;
            r.avg_ms = r.tokens.ms as f64 / n;
            r.avg_returns = r.returns as f64 / n;
            r
        })
        .collect();
    out.sort_by(|a, b| a.kind.is_some().cmp(&b.kind.is_some()).then(b.tasks.cmp(&a.tasks)).then(a.model.cmp(&b.model)));
    out
}

fn window(recs: &[Rec], days: i64, now: i64) -> (Window, Folded) {
    let f = fold(recs, now - days * DAY_MS, now);
    let mut w = Window { days, curator: f.curator.clone(), ..Window::default() };
    w.tokens.merge(&f.curator);
    for s in f.tasks.values() {
        w.tokens.merge(&s.tokens);
        if s.tokens.turns > 0 {
            w.tasks += 1;
        }
        if s.outcome.as_deref() == Some("done") {
            w.done += 1;
        }
        w.returns += s.returns.total();
    }
    (w, f)
}

pub fn project_stats_of(recs: &[Rec], days: i64, now: i64) -> ProjectStats {
    let days = days.clamp(1, 365);
    let windows: Vec<Window> = [1, 7, 30].iter().map(|d| window(recs, *d, now).0).collect();
    let (w, f) = window(recs, days, now);
    let mut time = Times::default();
    for s in f.tasks.values() {
        time.merge(&s.time);
    }
    let mut slowest: Vec<Slow> = f
        .spans
        .iter()
        .fold(BTreeMap::<(String, String), u64>::new(), |mut m, sp| {
            if active(&sp.phase) {
                *m.entry((sp.task.clone(), sp.phase.clone())).or_default() += (sp.to - sp.from).max(0) as u64;
            }
            m
        })
        .into_iter()
        .map(|((task, phase), ms)| {
            let s = f.tasks.get(&task);
            Slow { number: s.map_or(0, |s| s.number), title: s.map(|s| s.title.clone()).unwrap_or_default(), task, phase, ms }
        })
        .collect();
    slowest.sort_by_key(|s| std::cmp::Reverse(s.ms));
    slowest.truncate(5);
    let total = w.tokens.total();
    ProjectStats {
        windows,
        days,
        models: model_stats_of(&f).into_iter().filter(|m| m.kind.is_none()).collect(),
        time,
        curator_share: if total > 0 { f.curator.total() as f64 / total as f64 } else { 0.0 },
        tokens: w.tokens,
        curator: f.curator,
        curator_by_wake: f.curator_by_wake,
        wakes: f.wakes,
        slowest,
        has_data: !recs.is_empty(),
        cache_warnings: vec![],
        usd_rub: None,
    }
}
