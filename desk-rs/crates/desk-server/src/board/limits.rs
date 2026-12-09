//! Пределы ресурсов агентов задач, чтобы параллельные сборки не вешали машину (`desk_claude::cgroup`).
//!
//! Настройка — `board.agentLimits`, проект перекрывает отдельные ключи своим `scheduling.agentLimits`:
//! `{ "enabled": true, "memoryMaxMb": 0, "memoryHighMb": 0, "swapMaxMb": 1024, "totalMemoryMaxMb": 0,
//!    "cpuWeight": 30, "ioWeight": 30, "cargoJobs": 8 }`. Не заданное (0 у пределов памяти — тоже) считается от машины: всем агентам
//! вместе — 60 % памяти (срез `slvs.slice`), одному — полторы доли от `maxParallel`, но не меньше 3 ГиБ;
//! `CARGO_BUILD_JOBS` — половина ядер (0 — не задавать). Те же настройки на Linux, macOS и Windows:
//! как их держит каждая ОС — `desk_claude::cgroup` (своп и вес диска — только Linux).

use desk_claude::cgroup::ScopeLimits;
use desk_claude::ClaudeSetup;
use serde_json::Value;

use crate::Desk;

/// Что получит агент: scope с пределами и `CARGO_BUILD_JOBS`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Limits {
    pub scope: Option<ScopeLimits>,
    pub cargo_jobs: Option<u64>,
}

/// Пределы по настройке `v` для машины с `ram_mb` памяти (`None` — неизвестно) и `cpus` ядрами при
/// `parallel` агентах одновременно.
pub fn compute(v: &Value, ram_mb: Option<u64>, cpus: usize, parallel: usize) -> Limits {
    if v.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Limits::default();
    }
    let n = |k: &str| v.get(k).and_then(Value::as_u64);
    let parallel = parallel.max(1) as u64;
    // 0 у пределов памяти — «по машине», как и не заданное.
    let nz = |k: &str| n(k).filter(|v| *v > 0);
    let mut total = nz("totalMemoryMaxMb").or(ram_mb.map(|r| r * 6 / 10)).unwrap_or(0);
    if let Some(ram) = ram_mb {
        total = total.min(ram);
    }
    let mut max = nz("memoryMaxMb").unwrap_or(if total > 0 { (total * 3 / (2 * parallel)).max(3072) } else { 0 });
    if total > 0 {
        max = max.min(total);
    }
    let scope = ScopeLimits {
        unit: String::new(),
        memory_high_mb: n("memoryHighMb").unwrap_or(0),
        memory_max_mb: max,
        swap_max_mb: n("swapMaxMb").unwrap_or(1024),
        cpu_weight: n("cpuWeight").unwrap_or(30).clamp(1, 10_000) as u32,
        io_weight: n("ioWeight").unwrap_or(30).clamp(1, 10_000) as u32,
        total_memory_max_mb: total,
    };
    let jobs = n("cargoJobs").unwrap_or((cpus as u64 / 2).max(1));
    Limits { scope: Some(scope), cargo_jobs: (jobs > 0).then_some(jobs) }
}

/// `board.agentLimits` с ключами проекта поверх.
fn settings(desk: &Desk, pid: &str) -> Value {
    let mut v = desk.config().board.agent_limits.clone();
    if !v.is_object() {
        v = Value::Object(Default::default());
    }
    let project = super::tuning::entry(desk, pid).and_then(|e| e[super::schedule::LIVE_KEY].get("agentLimits").and_then(Value::as_object).cloned());
    for (k, x) in project.into_iter().flatten() {
        v[k] = x;
    }
    v
}

/// Пределы агенту задачи `task_id` и `CARGO_BUILD_JOBS`, если его не задали прогрев или владелец.
pub fn apply(desk: &Desk, pid: &str, task_id: &str, setup: &mut ClaudeSetup) {
    let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
    let parallel = super::schedule::SchedConfig::limit(desk, pid);
    let l = compute(&settings(desk, pid), desk_claude::cgroup::total_ram_mb(), cpus, parallel);
    if let Some(mut s) = l.scope {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        s.unit = format!("slvs-task-{task_id}-{ms}");
        setup.limits = Some(s);
    }
    if let Some(j) = l.cargo_jobs.filter(|_| !setup.env.iter().any(|(k, _)| k == "CARGO_BUILD_JOBS")) {
        setup.env.push(("CARGO_BUILD_JOBS".into(), j.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const GIB: u64 = 1024;

    #[test]
    fn defaults_follow_ram_cpus_and_parallel() {
        let l = compute(&Value::Null, Some(46 * GIB), 16, 4);
        let s = l.scope.unwrap();
        assert_eq!(s.total_memory_max_mb, 46 * GIB * 6 / 10);
        assert_eq!(s.memory_max_mb, s.total_memory_max_mb * 3 / 8);
        assert_eq!((s.memory_high_mb, s.swap_max_mb, s.cpu_weight, s.io_weight), (0, 1024, 30, 30));
        assert_eq!(l.cargo_jobs, Some(8));
        // Мало памяти и один агент: не меньше 3 ГиБ, но не больше общего потолка.
        let s = compute(&json!({}), Some(4 * GIB), 1, 1).scope.unwrap();
        assert_eq!((s.total_memory_max_mb, s.memory_max_mb), (4 * GIB * 6 / 10, 4 * GIB * 6 / 10));
        let s = compute(&json!({}), Some(16 * GIB), 4, 8).scope.unwrap();
        assert_eq!(s.memory_max_mb, 3072);
        assert_eq!(compute(&json!({}), Some(16 * GIB), 1, 8).cargo_jobs, Some(1));
        let zero = compute(&json!({ "memoryMaxMb": 0, "totalMemoryMaxMb": 0 }), Some(46 * GIB), 16, 4);
        assert_eq!(zero, compute(&Value::Null, Some(46 * GIB), 16, 4), "0 — как не задано");
    }

    #[test]
    fn settings_override_and_disable() {
        let v = json!({ "memoryMaxMb": 5000, "memoryHighMb": 4000, "swapMaxMb": 0, "totalMemoryMaxMb": 99_999_999, "cpuWeight": 0, "cargoJobs": 0 });
        let l = compute(&v, Some(32 * GIB), 16, 4);
        let s = l.scope.unwrap();
        assert_eq!((s.memory_max_mb, s.memory_high_mb, s.swap_max_mb, s.cpu_weight), (5000, 4000, 0, 1));
        assert_eq!(s.total_memory_max_mb, 32 * GIB, "общий потолок не больше памяти машины");
        assert_eq!(l.cargo_jobs, None, "cargoJobs 0 — не задавать");
        assert_eq!(compute(&json!({ "enabled": false }), Some(32 * GIB), 16, 4), Limits::default());
        // Память неизвестна: только заданное явно.
        let s = compute(&json!({}), None, 16, 4).scope.unwrap();
        assert_eq!((s.memory_max_mb, s.total_memory_max_mb), (0, 0));
    }
}
