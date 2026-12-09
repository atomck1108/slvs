//! Сторож памяти агентов там, где нет cgroup: macOS и Linux без `systemd-run --user` (`cgroup.rs`).
//!
//! Раз в [`TICK`] снимает таблицу процессов (pid, родитель, RSS), считает память дерева каждого агента
//! (`claude` и всё, что он запустил) и, как OOM-killer ядра в cgroup, останавливает самый крупный
//! процесс дерева, если дерево больше своего предела или все агенты вместе больше общего: обычно это
//! rustc или компоновщик, и агент видит упавшую команду. Сначала SIGTERM, если на следующем шаге тот же
//! процесс ещё жив — SIGKILL. Если самым крупным оказался сам `claude`, сессия кончается с причиной
//! ([`unregister`] → `ExitInfo::reason`). Windows сторож не нужен: там пределы держат Job Objects (`job.rs`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::session_log::SessionLog;

/// Как часто смотреть память.
pub const TICK: Duration = Duration::from_secs(3);

/// Процесс из снимка.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub rss_mb: u64,
}

/// Кого остановить и почему.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kill {
    /// Корень дерева агента (`claude`).
    pub root: u32,
    pub victim: u32,
    pub reason: String,
}

/// Деревья агентов: корень → процессы дерева (корень первым).
fn trees(procs: &[Proc], roots: &[u32]) -> HashMap<u32, Vec<Proc>> {
    let by_pid: HashMap<u32, Proc> = procs.iter().map(|p| (p.pid, *p)).collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        if p.ppid != p.pid {
            children.entry(p.ppid).or_default().push(p.pid);
        }
    }
    let mut out = HashMap::new();
    for &root in roots {
        let Some(r) = by_pid.get(&root) else { continue };
        let mut tree = vec![*r];
        let mut i = 0;
        let mut seen = HashSet::from([root]);
        while i < tree.len() {
            for c in children.get(&tree[i].pid).into_iter().flatten() {
                if seen.insert(*c) {
                    tree.push(by_pid[c]);
                }
            }
            i += 1;
        }
        out.insert(root, tree);
    }
    out
}

/// Решение по снимку `procs`: `agents` — (корень, предел МиБ, 0 — без предела), `total_mb` — общий
/// предел всех агентов (0 — нет).
pub fn decide(procs: &[Proc], agents: &[(u32, u64)], total_mb: u64) -> Vec<Kill> {
    let roots: Vec<u32> = agents.iter().map(|(r, _)| *r).collect();
    let trees = trees(procs, &roots);
    let sum = |t: &[Proc]| t.iter().map(|p| p.rss_mb).sum::<u64>();
    let largest = |t: &[Proc], skip: &HashSet<u32>| t.iter().filter(|p| !skip.contains(&p.pid)).max_by_key(|p| (p.rss_mb, p.pid)).copied();
    let mut kills = Vec::new();
    let mut victims: HashSet<u32> = HashSet::new();
    for &(root, cap) in agents {
        let Some(t) = trees.get(&root) else { continue };
        let used = sum(t);
        if cap > 0 && used > cap {
            if let Some(v) = largest(t, &victims) {
                victims.insert(v.pid);
                kills.push(Kill { root, victim: v.pid, reason: format!("память агента {used} МиБ больше предела {cap} МиБ: остановлен самый крупный процесс (pid {}, {} МиБ)", v.pid, v.rss_mb) });
            }
        }
    }
    if total_mb > 0 {
        let mut all: u64 = trees.values().map(|t| sum(t)).sum();
        let start = all;
        all -= procs.iter().filter(|p| victims.contains(&p.pid)).map(|p| p.rss_mb).sum::<u64>();
        while all > total_mb {
            let pick = trees.iter().filter_map(|(root, t)| largest(t, &victims).map(|p| (*root, p))).max_by_key(|(_, p)| (p.rss_mb, p.pid));
            let Some((root, v)) = pick else { break };
            victims.insert(v.pid);
            all = all.saturating_sub(v.rss_mb);
            kills.push(Kill { root, victim: v.pid, reason: format!("все агенты вместе {start} МиБ больше общего предела {total_mb} МиБ: остановлен самый крупный процесс (pid {}, {} МиБ)", v.pid, v.rss_mb) });
        }
    }
    kills
}

struct Agent {
    cap_mb: u64,
    log: Arc<SessionLog>,
}

#[derive(Default)]
struct State {
    agents: HashMap<u32, Agent>,
    total_mb: u64,
    /// Кому уже послан SIGTERM: на следующем шаге — SIGKILL.
    termed: HashSet<u32>,
    /// Корень остановлен сторожем: причина для `ExitInfo`.
    reasons: HashMap<u32, String>,
    /// Память дерева на последнем шаге (для `get_task`).
    used: HashMap<u32, u64>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Следить за деревом процесса `root`.
pub fn register(root: u32, cap_mb: u64, total_mb: u64, log: Arc<SessionLog>) {
    {
        let mut s = state().lock().unwrap();
        s.agents.insert(root, Agent { cap_mb, log });
        s.total_mb = total_mb;
    }
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("slvs-watchdog".into()).spawn(|| loop {
            std::thread::sleep(TICK);
            tick();
        });
    });
}

/// Перестать следить; причина, если сам `root` остановлен сторожем.
pub fn unregister(root: u32) -> Option<String> {
    let mut s = state().lock().unwrap();
    s.agents.remove(&root);
    s.used.remove(&root);
    s.reasons.remove(&root)
}

/// Память дерева агента на последнем шаге сторожа, МиБ.
pub fn used_mb(root: u32) -> Option<u64> {
    state().lock().unwrap().used.get(&root).copied()
}

fn tick() {
    let (agents, total) = {
        let s = state().lock().unwrap();
        if s.agents.is_empty() {
            return;
        }
        (s.agents.iter().map(|(r, a)| (*r, a.cap_mb)).collect::<Vec<_>>(), s.total_mb)
    };
    let Some(procs) = snapshot() else { return };
    let kills = decide(&procs, &agents, total);
    let roots: Vec<u32> = agents.iter().map(|(r, _)| *r).collect();
    let mut s = state().lock().unwrap();
    s.used = trees(&procs, &roots).into_iter().map(|(r, t)| (r, t.iter().map(|p| p.rss_mb).sum())).collect();
    let mut termed = HashSet::new();
    for k in kills {
        let hard = s.termed.contains(&k.victim);
        let sig = if hard { "SIGKILL" } else { "SIGTERM" };
        tracing::warn!("сторож памяти: {} ({sig})", k.reason);
        if let Some(a) = s.agents.get(&k.root) {
            a.log.write("watchdog", &format!("{} ({sig})", k.reason));
        }
        if k.victim == k.root {
            s.reasons.insert(k.root, format!("Агент остановлен панелью: {}", k.reason));
        }
        signal(k.victim, hard);
        termed.insert(k.victim);
    }
    s.termed = termed;
}

#[cfg(unix)]
fn signal(pid: u32, hard: bool) {
    // SAFETY: kill(2) с pid из только что снятой таблицы процессов.
    unsafe {
        libc::kill(pid as libc::pid_t, if hard { libc::SIGKILL } else { libc::SIGTERM });
    }
}

#[cfg(not(unix))]
fn signal(_pid: u32, _hard: bool) {}

/// Таблица процессов: Linux — `/proc`, macOS и прочие unix — `ps`.
fn snapshot() -> Option<Vec<Proc>> {
    if cfg!(target_os = "linux") {
        return Some(proc_table());
    }
    if cfg!(windows) {
        return None;
    }
    let out = crate::command::std_command("ps").args(["-axo", "pid=,ppid=,rss="]).output().ok()?;
    Some(parse_ps(&String::from_utf8_lossy(&out.stdout)))
}

/// Вывод `ps -axo pid=,ppid=,rss=` (RSS в КиБ).
fn parse_ps(s: &str) -> Vec<Proc> {
    s.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace().map(|x| x.parse::<u64>().ok());
            Some(Proc { pid: it.next()?? as u32, ppid: it.next()?? as u32, rss_mb: it.next()?? / 1024 })
        })
        .collect()
}

fn proc_table() -> Vec<Proc> {
    #[cfg(unix)]
    // SAFETY: sysconf без побочных эффектов.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
    #[cfg(not(unix))]
    let page = 4096u64;
    let Ok(dir) = std::fs::read_dir("/proc") else { return vec![] };
    dir.filter_map(|e| {
        let pid: u32 = e.ok()?.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // После «(comm)»: state ppid … rss (24-е поле всей строки, 22-е после comm).
        let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        Some(Proc { pid, ppid: rest.get(1)?.parse().ok()?, rss_mb: rest.get(21)?.parse::<u64>().ok()? * page / (1024 * 1024) })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, rss_mb: u64) -> Proc {
        Proc { pid, ppid, rss_mb }
    }

    /// Два агента: 10 (claude) → 11 (cargo) → 12, 13 (rustc); 20 (claude) → 21.
    fn table() -> Vec<Proc> {
        vec![p(1, 0, 50), p(10, 1, 300), p(11, 10, 100), p(12, 11, 3000), p(13, 11, 2000), p(20, 1, 400), p(21, 20, 1000), p(99, 1, 9000)]
    }

    #[test]
    fn over_own_cap_kills_largest_process_of_that_tree_only() {
        let k = decide(&table(), &[(10, 5000), (20, 5000)], 0);
        assert_eq!(k.len(), 1);
        assert_eq!((k[0].root, k[0].victim), (10, 12));
        assert!(k[0].reason.contains("5400 МиБ больше предела 5000"), "{}", k[0].reason);
        assert!(decide(&table(), &[(10, 6000), (20, 0)], 0).is_empty(), "в пределах и без предела — никого");
    }

    #[test]
    fn over_total_kills_largest_across_agents_until_under() {
        // Вместе 6800 МиБ (чужой 99 не в счёт), общий предел 4000: 12 (3000) → 3800 ≤ 4000.
        let k = decide(&table(), &[(10, 0), (20, 0)], 4000);
        assert_eq!(k.iter().map(|k| k.victim).collect::<Vec<_>>(), [12]);
        // Предел 2000: ещё 13 (2000) → 1800.
        let k = decide(&table(), &[(10, 0), (20, 0)], 2000);
        assert_eq!(k.iter().map(|k| k.victim).collect::<Vec<_>>(), [12, 13]);
        // Уже остановленный по своему пределу не выбирается второй раз.
        let k = decide(&table(), &[(10, 5000), (20, 0)], 4000);
        assert_eq!(k.iter().map(|k| k.victim).collect::<Vec<_>>(), [12]);
    }

    #[test]
    fn root_is_victim_when_it_is_largest_and_ps_parses() {
        let k = decide(&[p(10, 1, 900), p(11, 10, 100)], &[(10, 500)], 0);
        assert_eq!((k[0].root, k[0].victim), (10, 10));
        assert_eq!(parse_ps("  10     1  2048\n 11 10 1024\nмусор\n"), [p(10, 1, 2), p(11, 10, 1)]);
    }
}
