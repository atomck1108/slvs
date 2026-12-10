//! Журнал сборки: этапы, оценка времени и хода обновления.

use super::*;


/// Что видно в журнале сборки.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LogProgress {
    /// Этапы по порядку: ключ, номер, всего, начало (секунды Unix).
    pub stages: Vec<(String, usize, usize, i64)>,
    /// Строк `Compiling …` после начала этапа cargo.
    pub compiled: usize,
    pub finished: bool,
    pub bundling: bool,
    /// Код и время выхода обёртки.
    pub exit: Option<(i32, i64)>,
}

pub fn parse_log(text: &str) -> LogProgress {
    let mut p = LogProgress::default();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("##SLVS-STAGE ") {
            let mut it = rest.split_whitespace();
            let (Some(pos), Some(key)) = (it.next(), it.next()) else { continue };
            let time = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let (i, n) = pos.split_once('/').unwrap_or((pos, "6"));
            p.stages.push((key.to_string(), i.parse().unwrap_or(0), n.parse().unwrap_or(6), time));
            continue;
        }
        if let Some(rest) = t.strip_prefix("##SLVS-EXIT ") {
            let mut it = rest.split_whitespace();
            let code = it.next().and_then(|s| s.parse().ok()).unwrap_or(-1);
            let time = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            p.exit = Some((code, time));
            continue;
        }
        if p.stages.last().is_some_and(|s| s.0 == "cargo") {
            if t.starts_with("Compiling ") {
                p.compiled += 1;
            } else if t.starts_with("Finished ") {
                p.finished = true;
            } else if t.starts_with("Bundling ") {
                p.bundling = true;
            }
        }
    }
    p
}

pub(super) fn stage_label(key: &str, lang: Lang) -> &'static str {
    match STAGES.iter().position(|s| s.0 == key) {
        Some(i) => lang.tr(STAGES[i].1, STAGES_EN[i]),
        None => lang.tr("Сборка", "Build"),
    }
}

/// Доли этапов: по прошлой сборке, если она записана целиком, иначе по умолчанию.
pub(super) fn stage_weights(history: &History) -> (Vec<f64>, Option<Vec<f64>>) {
    let secs: Option<Vec<f64>> = STAGES.iter().map(|s| history.stages.get(s.0).copied().filter(|v| *v >= 0.0)).collect();
    match secs {
        Some(secs) if secs.iter().sum::<f64>() > 1.0 => {
            let total: f64 = secs.iter().sum();
            // Ни один этап не схлопывается в ноль: на полосе он всё равно виден.
            let w: Vec<f64> = secs.iter().map(|s| (s / total).max(0.005)).collect();
            let sum: f64 = w.iter().sum();
            (w.iter().map(|x| x / sum).collect(), Some(secs))
        }
        _ => (STAGES.iter().map(|s| s.2).collect(), None),
    }
}

/// Ход обновления: доля, этап, оценка «осталось» (секунды).
pub fn estimate(
    log: &LogProgress,
    pulling: bool,
    run_started: i64,
    now: i64,
    history: &History,
    crate_total: usize,
    lang: Lang,
) -> (f64, StageInfo, Option<u64>) {
    let (weights, secs) = stage_weights(history);
    let (key, index, total, since) = match log.stages.last() {
        Some((k, i, n, t)) if !pulling => (k.clone(), *i, *n, *t),
        _ => ("pull".to_string(), 1, STAGES.len(), run_started),
    };
    let si = STAGES.iter().position(|s| s.0 == key).unwrap_or(3);
    let in_stage = (now - since).max(0) as f64;
    let expected = secs.as_ref().map(|s| s[si]).unwrap_or(STAGES[si].2 * DEFAULT_TOTAL_SECS).max(1.0);
    let time_frac = (in_stage / expected).min(0.9);
    let mut label = stage_label(&key, lang).to_string();
    let frac = if key == "cargo" {
        let total_crates = crate_total.max(log.compiled).max(1);
        let done = log.compiled.min(total_crates);
        label = match lang {
            Lang::Ru => format!("Сборка Rust: {done}/{total_crates}"),
            Lang::En => format!("Building Rust: {done}/{total_crates}"),
        };
        let count_frac = log.compiled as f64 / total_crates as f64 * 0.95;
        let mut f = count_frac.max(time_frac * 0.95).min(0.95);
        if log.finished {
            f = f.max(0.96);
        }
        if log.bundling {
            f = f.max(0.97);
            label = lang.tr("Упаковка AppImage", "Packaging the AppImage").into();
        }
        f
    } else {
        time_frac
    };
    let before: f64 = weights[..si].iter().sum();
    let progress = (before + weights[si] * frac).clamp(0.0, 0.99);
    let elapsed = (now - run_started).max(0) as f64;
    let eta = match &secs {
        Some(s) => Some(s[si] * (1.0 - frac) + s[si + 1..].iter().sum::<f64>()),
        None if progress > 0.03 => Some(elapsed * (1.0 - progress) / progress),
        None => Some(DEFAULT_TOTAL_SECS * (1.0 - progress)),
    };
    (progress, StageInfo { key, index, total, label }, eta.map(|e| e.max(0.0).round() as u64))
}

/// Длительности этапов успешной сборки (последний этап — до выхода обёртки).
pub fn stage_durations(log: &LogProgress, run_started: i64, pulled: Option<i64>) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    if let Some(p) = pulled {
        out.insert("pull".to_string(), (p - run_started).max(0) as f64);
    }
    let end = log.exit.map(|e| e.1).unwrap_or(0);
    for (i, (key, _, _, start)) in log.stages.iter().enumerate() {
        let next = log.stages.get(i + 1).map(|s| s.3).unwrap_or(end);
        if *start > 0 && next >= *start {
            *out.entry(key.clone()).or_insert(0.0) += (next - start) as f64;
        }
    }
    out
}

pub(super) fn tail_lines(text: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("##SLVS-")).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.chars().take(400).collect()).collect()
}
