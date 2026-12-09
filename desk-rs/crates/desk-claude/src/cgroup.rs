//! Пределы ресурсов агента задачи доски, чтобы сборки агентов не вешали машину.
//!
//! На Linux `claude` агента (и всё, что он запускает: шелл, cargo, браузеры) идёт в свою cgroup —
//! transient scope systemd пользователя в общем срезе [`SLICE`]: `systemd-run --user --scope` регистрирует
//! scope и делает `exec` (PID, пайпы и `kill` — те же). У scope: `MemoryMax` (превышение — ядро убивает
//! самый крупный процесс scope, обычно rustc, а не `claude`), `MemorySwapMax`, `CPUWeight`/`IOWeight`
//! ниже обычных 100 и `OOMPolicy=continue` (по умолчанию systemd после OOM-убийства остановил бы весь
//! scope вместе с агентом). Срез [`SLICE`] получает общий потолок памяти и вес CPU (`systemctl --user
//! set-property --runtime`): рабочий стол в `app.slice` выигрывает у агентов.
//!
//! `MemoryHigh` — только по настройке: при росте анонимной памяти выше `MemoryHigh` ядро душит процесс
//! (`mem_cgroup_handle_over_high`) до `MemoryMax` минутами, вместо понятного убийства.
//!
//! Те же настройки на других ОС (бэкенд выбирает [`detect`]):
//! - Linux без `systemd-run --user` и macOS — `nice` (+ `ionice` на Linux) и сторож памяти
//!   (`watchdog.rs`: предел дерева агента и общий предел всех агентов);
//! - Windows — Job Object на дерево агента, вложенный в общий (`job.rs`), приоритет ниже обычного.
//!
//! Своп и вес диска есть только у cgroup: на других ОС эти настройки не действуют.

use std::ffi::OsString;
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Срез systemd пользователя для всех агентов панели.
pub const SLICE: &str = "slvs.slice";

/// Пределы одного агента (`ClaudeSetup::limits`); МиБ, 0 — не задавать.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScopeLimits {
    /// Имя scope без `.scope` (символы вне `[A-Za-z0-9_-]` заменяются).
    pub unit: String,
    pub memory_high_mb: u64,
    pub memory_max_mb: u64,
    pub swap_max_mb: u64,
    pub cpu_weight: u32,
    pub io_weight: u32,
    /// Общий потолок памяти всех агентов (срез [`SLICE`]).
    pub total_memory_max_mb: u64,
}

/// Чем обернуть запуск.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrap {
    /// `systemd-run --user --scope`.
    Scope,
    /// `nice` (+ `ionice`, если есть).
    Nice { ionice: bool },
    /// Как есть (Windows: пределы держит Job Object, `job.rs`).
    Plain,
}

impl Wrap {
    /// Нужен ли сторож памяти (`watchdog.rs`): нет ни cgroup, ни Job Object.
    pub fn needs_watchdog(self) -> bool {
        !cfg!(windows) && self != Wrap::Scope
    }
}

/// Что умеет эта машина (проверяется один раз).
pub fn detect() -> Wrap {
    static WRAP: OnceLock<Wrap> = OnceLock::new();
    *WRAP.get_or_init(|| {
        if cfg!(windows) {
            return Wrap::Plain;
        }
        if !cfg!(target_os = "linux") {
            return if crate::command::which("nice".as_ref()).is_some() { Wrap::Nice { ionice: false } } else { Wrap::Plain };
        }
        let ionice = crate::command::which("ionice".as_ref()).is_some();
        let scope = crate::command::which("systemd-run".as_ref()).is_some()
            && crate::command::std_command("systemd-run")
                .args(["--user", "--scope", "--quiet", "--collect", "-p", "CPUWeight=100", "--", "true"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
        if scope {
            Wrap::Scope
        } else if crate::command::which("nice".as_ref()).is_some() {
            Wrap::Nice { ionice }
        } else {
            Wrap::Plain
        }
    })
}

fn unit_name(raw: &str) -> String {
    let s: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).collect();
    if s.is_empty() {
        "slvs-agent".into()
    } else {
        s
    }
}

/// Программа и аргументы запуска `program args` под пределами (чистая функция).
pub fn wrap_argv(wrap: Wrap, l: &ScopeLimits, program: &Path, args: &[String]) -> (OsString, Vec<OsString>) {
    let tail = || std::iter::once(program.as_os_str().to_owned()).chain(args.iter().map(OsString::from));
    let ionice = ["ionice", "-c", "2", "-n", "7"].map(OsString::from);
    match wrap {
        Wrap::Plain => (program.as_os_str().to_owned(), args.iter().map(OsString::from).collect()),
        Wrap::Nice { ionice: io } => {
            let mut a: Vec<OsString> = ["-n", "10"].map(OsString::from).into();
            if io {
                a.extend(ionice);
            }
            a.extend(tail());
            ("nice".into(), a)
        }
        Wrap::Scope => {
            let mut a: Vec<String> = vec![
                "--user".into(),
                "--scope".into(),
                "--quiet".into(),
                "--collect".into(),
                format!("--unit={}", unit_name(&l.unit)),
                format!("--slice={SLICE}"),
                "-p".into(),
                "OOMPolicy=continue".into(),
            ];
            let mut prop = |k: &str, v: String| {
                a.push("-p".into());
                a.push(format!("{k}={v}"));
            };
            if l.memory_max_mb > 0 {
                if l.memory_high_mb > 0 && l.memory_high_mb < l.memory_max_mb {
                    prop("MemoryHigh", format!("{}M", l.memory_high_mb));
                }
                prop("MemoryMax", format!("{}M", l.memory_max_mb));
                prop("MemorySwapMax", format!("{}M", l.swap_max_mb));
            }
            if l.cpu_weight > 0 {
                prop("CPUWeight", l.cpu_weight.to_string());
            }
            if l.io_weight > 0 {
                prop("IOWeight", l.io_weight.to_string());
            }
            a.push("--".into());
            let mut a: Vec<OsString> = a.into_iter().map(OsString::from).collect();
            // io-контроллер пользователю systemd обычно не делегирован: приоритет диска — ionice.
            a.extend(ionice);
            a.extend(tail());
            ("systemd-run".into(), a)
        }
    }
}

/// Свойства общего среза агентов для `systemctl --user set-property --runtime`.
pub fn slice_props(l: &ScopeLimits) -> Vec<String> {
    let mut p = Vec::new();
    if l.total_memory_max_mb > 0 {
        p.push(format!("MemoryMax={}M", l.total_memory_max_mb));
    }
    if l.cpu_weight > 0 {
        p.push(format!("CPUWeight={}", l.cpu_weight));
    }
    if l.io_weight > 0 {
        p.push(format!("IOWeight={}", l.io_weight));
    }
    p
}

/// Переменные, без которых `systemd-run --user` не найдёт менеджер (окружение процесса чистое).
pub const USER_BUS_VARS: [&str; 2] = ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"];

/// Память машины в МиБ.
pub fn total_ram_mb() -> Option<u64> {
    #[cfg(windows)]
    return crate::job::total_ram_mb();
    #[cfg(not(windows))]
    {
        if cfg!(target_os = "linux") {
            meminfo_mb()
        } else {
            let out = crate::command::std_command("sysctl").args(["-n", "hw.memsize"]).output().ok()?;
            String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok().map(|b| b / (1024 * 1024))
        }
    }
}

/// `/proc/meminfo`, `MemTotal`.
#[cfg_attr(windows, allow(dead_code))]
fn meminfo_mb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = s.lines().find_map(|l| l.strip_prefix("MemTotal:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb / 1024)
}

/// Потребление cgroup процесса (Linux, cgroup v2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub cgroup: String,
    pub memory_mb: u64,
    pub memory_peak_mb: Option<u64>,
    pub memory_max_mb: Option<u64>,
    pub swap_mb: Option<u64>,
    pub cpu_secs: Option<u64>,
}

pub fn usage(pid: u32) -> Option<Usage> {
    let cg = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = cg.lines().find_map(|l| l.strip_prefix("0::"))?.trim().to_string();
    let dir = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
    let num = |f: &str| std::fs::read_to_string(dir.join(f)).ok().and_then(|s| s.trim().parse::<u64>().ok());
    let mb = |f: &str| num(f).map(|b| b / (1024 * 1024));
    let cpu = std::fs::read_to_string(dir.join("cpu.stat"))
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("usage_usec ")).and_then(|v| v.trim().parse::<u64>().ok()))
        .map(|us| us / 1_000_000);
    Some(Usage { memory_mb: mb("memory.current")?, memory_peak_mb: mb("memory.peak"), memory_max_mb: mb("memory.max"), swap_mb: mb("memory.swap.current"), cpu_secs: cpu, cgroup: path })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim() -> ScopeLimits {
        ScopeLimits { unit: "slvs-task-board:7d44/x".into(), memory_high_mb: 0, memory_max_mb: 8192, swap_max_mb: 1024, cpu_weight: 30, io_weight: 30, total_memory_max_mb: 20000 }
    }

    fn strs(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn scope_wraps_claude_with_limits_and_ionice() {
        let (p, a) = wrap_argv(Wrap::Scope, &lim(), Path::new("/bin/claude"), &["--x".into()]);
        assert_eq!(p, "systemd-run");
        let a = strs(&a);
        let dash = a.iter().position(|s| s == "--").unwrap();
        assert_eq!(&a[dash + 1..], ["ionice", "-c", "2", "-n", "7", "/bin/claude", "--x"]);
        let head = a[..dash].join(" ");
        assert!(head.starts_with("--user --scope --quiet --collect --unit=slvs-task-board-7d44-x --slice=slvs.slice -p OOMPolicy=continue"), "{head}");
        for p in ["MemoryMax=8192M", "MemorySwapMax=1024M", "CPUWeight=30", "IOWeight=30"] {
            assert!(head.contains(p), "{p} в {head}");
        }
        assert!(!head.contains("MemoryHigh"));
    }

    #[test]
    fn memory_high_only_below_max_and_zero_means_unset() {
        let l = ScopeLimits { memory_high_mb: 6000, ..lim() };
        assert!(strs(&wrap_argv(Wrap::Scope, &l, Path::new("c"), &[]).1).contains(&"MemoryHigh=6000M".into()));
        let l = ScopeLimits { memory_high_mb: 9000, ..lim() };
        assert!(!strs(&wrap_argv(Wrap::Scope, &l, Path::new("c"), &[]).1).iter().any(|s| s.starts_with("MemoryHigh")));
        let l = ScopeLimits { memory_max_mb: 0, cpu_weight: 0, io_weight: 0, total_memory_max_mb: 0, ..lim() };
        let a = strs(&wrap_argv(Wrap::Scope, &l, Path::new("c"), &[]).1);
        assert!(!a.iter().any(|s| s.starts_with("Memory") || s.starts_with("CPU") || s.starts_with("IO")), "{a:?}");
        assert!(slice_props(&l).is_empty());
        assert_eq!(slice_props(&lim()), ["MemoryMax=20000M", "CPUWeight=30", "IOWeight=30"]);
    }

    #[test]
    fn fallback_nice_and_plain() {
        let (p, a) = wrap_argv(Wrap::Nice { ionice: true }, &lim(), Path::new("claude"), &["-p".into()]);
        assert_eq!((p.to_string_lossy().as_ref(), strs(&a)), ("nice", ["-n", "10", "ionice", "-c", "2", "-n", "7", "claude", "-p"].map(String::from).to_vec()));
        let (_, a) = wrap_argv(Wrap::Nice { ionice: false }, &lim(), Path::new("claude"), &[]);
        assert_eq!(strs(&a), ["-n", "10", "claude"]);
        let (p, a) = wrap_argv(Wrap::Plain, &lim(), Path::new("claude"), &["-p".into()]);
        assert_eq!((p.to_string_lossy().as_ref(), strs(&a)), ("claude", vec!["-p".to_string()]));
    }
}
