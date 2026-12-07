//! Что установлено и как запущено: программа, версия, флаги входа, конфиг, юнит systemd,
//! процесс, порт. Только чтение: ничего не меняет.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use super::core::{read_keys, AdminState, Ctx, BINARY, CLIENT_KEY, MANAGEMENT_KEY, OUR_UNIT, UNIT_MARK};
use super::yaml_edit as y;

const NAMES: [&str; 3] = if cfg!(windows) { [BINARY, "cliproxyapi.exe", "CLIProxyAPI.exe"] } else { [BINARY, "cliproxyapi", "CLIProxyAPI"] };

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UnitInfo {
    pub name: String,
    pub path: Option<PathBuf>,
    /// Создан панелью (есть метка в файле).
    pub ours: bool,
    /// Панель им управляет (свой или принятый).
    pub managed: bool,
    pub binary: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub working_dir: Option<PathBuf>,
    pub active: Option<String>,
    pub enabled: Option<String>,
    pub main_pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProcInfo {
    pub pid: u32,
    pub exe: Option<PathBuf>,
    pub config: Option<PathBuf>,
    /// Запущен панелью без systemd.
    pub supervised: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyState {
    /// Задан в `keys.env`.
    pub in_file: bool,
    /// Перекрыт переменной окружения панели.
    pub in_env: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    pub binary: Option<PathBuf>,
    pub version: Option<String>,
    pub login_flags: Vec<String>,
    pub config: Option<PathBuf>,
    pub config_exists: bool,
    pub config_error: Option<String>,
    pub config_layout: Option<&'static str>,
    pub auth_dir: Option<PathBuf>,
    pub host: String,
    pub port: u16,
    pub base_url: String,
    pub reachable: bool,
    pub systemd: bool,
    /// macOS: прокси держит launchd (LaunchAgent `local.slvs.cliproxy`, `launchd.rs`).
    pub launchd: bool,
    pub units: Vec<UnitInfo>,
    pub process: Option<ProcInfo>,
    pub keys_file: PathBuf,
    pub client_key: KeyState,
    pub management_key: KeyState,
    /// Клиентский ключ из keys.env есть в списке ключей конфига.
    pub client_key_in_config: Option<bool>,
    pub management_in_config: bool,
    pub install_dir: PathBuf,
    /// Windows: автозапуск ключом `HKCU\…\Run` (`None` — на других ОС, там юнит systemd).
    pub run_key: Option<bool>,
}

impl Detected {
    pub fn managed_unit(&self) -> Option<&UnitInfo> {
        self.units.iter().find(|u| u.managed)
    }
    pub fn running(&self) -> bool {
        self.process.is_some() || self.managed_unit().is_some_and(|u| u.active.as_deref() == Some("active"))
    }
}

pub fn is_exec(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.is_file() && std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Значение `--config`/`-config` из аргументов.
pub fn config_arg(args: &[String]) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let a = a.trim_start_matches('-');
        if a == "config" {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix("config=") {
            return Some(v.to_string());
        }
    }
    None
}

/// Слова строки команды с учётом кавычек (для `ExecStart=`).
pub fn split_command(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut q, mut any) = (None::<char>, false);
    for c in s.chars() {
        match (q, c) {
            (None, '"' | '\'') => {
                q = Some(c);
                any = true;
            }
            (Some(x), c) if c == x => q = None,
            (None, c) if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (_, c) => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// Разобрать файл юнита.
pub fn parse_unit(name: &str, path: Option<PathBuf>, text: &str) -> UnitInfo {
    let mut u = UnitInfo { name: name.to_string(), path, ours: text.contains(UNIT_MARK), ..Default::default() };
    for line in text.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("ExecStart=") {
            let words = split_command(v.trim_start_matches(['@', '-', ':', '+', '!']));
            u.binary = words.first().map(PathBuf::from);
            u.config = config_arg(&words[1.min(words.len())..]).map(PathBuf::from);
        } else if let Some(v) = l.strip_prefix("WorkingDirectory=") {
            u.working_dir = Some(PathBuf::from(v.trim().trim_start_matches('-')));
        }
    }
    if let (Some(c), Some(w)) = (&u.config, &u.working_dir) {
        if c.is_relative() {
            u.config = Some(w.join(c));
        }
    }
    u
}

fn looks_like_proxy_unit(name: &str, text: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("cli-proxy") || n.contains("cliproxy") || text.lines().any(|l| l.trim().starts_with("ExecStart=") && NAMES.iter().any(|b| l.contains(b)))
}

/// Юниты пользователя, похожие на CLIProxy: файлы в папках systemd пользователя.
pub fn find_units(ctx: &Ctx, state: &AdminState) -> Vec<UnitInfo> {
    let dirs = [ctx.user_unit_dir(), ctx.home.join(".local/share/systemd/user"), PathBuf::from("/etc/systemd/user"), PathBuf::from("/usr/lib/systemd/user")];
    let mut out: Vec<UnitInfo> = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".service") || out.iter().any(|u| u.name == name) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            if looks_like_proxy_unit(&name, &text) {
                let mut u = parse_unit(&name, Some(e.path()), &text);
                u.managed = state.unit.as_deref() == Some(name.as_str()) || (u.ours && state.unit.is_none());
                out.push(u);
            }
        }
    }
    out
}

pub async fn systemd_available(ctx: &Ctx) -> bool {
    ctx.run("systemctl", &["--user", "show-environment"], Duration::from_secs(3)).await.is_ok_and(|o| o.ok())
}

/// Состояние юнитов: active, enabled, MainPID.
pub async fn fill_unit_state(ctx: &Ctx, units: &mut [UnitInfo]) {
    for u in units {
        let t = Duration::from_secs(3);
        if let Ok(o) = ctx.run("systemctl", &["--user", "show", "-p", "ActiveState", "-p", "UnitFileState", "-p", "MainPID", &u.name], t).await {
            for l in o.stdout.lines() {
                match l.split_once('=') {
                    Some(("ActiveState", v)) => u.active = Some(v.to_string()),
                    Some(("UnitFileState", v)) => u.enabled = Some(v.to_string()),
                    Some(("MainPID", v)) => u.main_pid = v.parse().ok().filter(|p| *p > 0),
                    _ => {}
                }
            }
        }
    }
}

/// Запущенный прокси на Windows: `tasklist` по имени программы (путь и аргументы он не показывает —
/// программа и конфиг берутся из запомненных панелью).
#[cfg(windows)]
pub fn find_process(_ctx: &Ctx) -> Option<ProcInfo> {
    let filter = format!("IMAGENAME eq {BINARY}");
    let out = desk_claude::command::std_command("tasklist").args(["/FO", "CSV", "/NH", "/FI", &filter]).output().ok()?;
    let pid = tasklist_pids(&String::from_utf8_lossy(&out.stdout)).into_iter().next()?;
    Some(ProcInfo { pid, exe: None, config: None, supervised: false })
}

/// PID из вывода `tasklist /FO CSV /NH` (`"имя","PID",…`; «INFO: …» — нет процессов).
pub fn tasklist_pids(text: &str) -> Vec<u32> {
    text.lines().filter_map(|l| l.split(',').nth(1)?.trim().trim_matches('"').parse().ok()).collect()
}

/// Жив ли процесс: `/proc/<pid>` (Linux), `ps -p` (macOS — там нет `/proc`), `tasklist` (Windows).
pub fn pid_alive(ctx: &Ctx, pid: u32) -> bool {
    if cfg!(windows) {
        let filter = format!("PID eq {pid}");
        return desk_claude::command::std_command("tasklist")
            .args(["/FO", "CSV", "/NH", "/FI", &filter])
            .output()
            .is_ok_and(|o| tasklist_pids(&String::from_utf8_lossy(&o.stdout)).contains(&pid));
    }
    if !ctx.proc_root.is_dir() {
        return desk_claude::command::std_command("ps")
            .args(["-p", &pid.to_string(), "-o", "pid="])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == pid.to_string());
    }
    ctx.proc_root.join(pid.to_string()).exists()
}

/// Процессы прокси из `ps -axww -o pid=,comm=` (macOS: `comm` — полный путь программы).
pub fn ps_proxy_pids(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|l| {
            let (pid, comm) = l.trim_start().split_once(char::is_whitespace)?;
            let comm = comm.trim();
            let name = Path::new(comm).file_name()?.to_str()?;
            if !NAMES.contains(&name) {
                return None;
            }
            Some((pid.parse().ok()?, comm.to_string()))
        })
        .collect()
}

/// Аргументы процесса из `ps -o args=`: строка без кавычек, поэтому путь программы (из `comm`)
/// отрезается целиком, а значение флага может содержать пробелы — до следующего `-флага`.
pub fn ps_args(exe: &str, line: &str) -> Vec<String> {
    let rest = line.trim().strip_prefix(exe).unwrap_or_else(|| line.trim().split_once(' ').map_or("", |x| x.1));
    let mut out: Vec<String> = vec![exe.to_string()];
    for w in rest.split_whitespace() {
        let join = out.len() > 1 && !w.starts_with('-') && !out[out.len() - 1].starts_with('-');
        match out.last_mut() {
            Some(prev) if join => {
                prev.push(' ');
                prev.push_str(w);
            }
            _ => out.push(w.to_string()),
        }
    }
    out
}

/// Запущенный прокси без `/proc` (macOS): `ps`.
#[cfg(not(windows))]
fn find_process_ps(ctx: &Ctx) -> Option<ProcInfo> {
    let out = desk_claude::command::std_command("ps").args(["-axww", "-o", "pid=,comm="]).output().ok()?;
    let mut found = ps_proxy_pids(&String::from_utf8_lossy(&out.stdout));
    found.sort();
    for (pid, comm) in found {
        let o = desk_claude::command::std_command("ps").args(["-ww", "-o", "args=", "-p", &pid.to_string()]).output().ok()?;
        let args = ps_args(&comm, &String::from_utf8_lossy(&o.stdout));
        if args.iter().any(|a| a.ends_with("-login") || a == "-h" || a == "--help") {
            continue;
        }
        let exe = Some(PathBuf::from(&comm)).filter(|p| p.is_absolute());
        let config = config_arg(&args[1..]).map(|c| ctx.expand(&c)).filter(|p| p.is_absolute());
        return Some(ProcInfo { pid, exe, config, supervised: false });
    }
    None
}

/// Запущенный прокси: процесс с именем программы в `/proc` (без `/proc` — `ps`).
#[cfg(not(windows))]
pub fn find_process(ctx: &Ctx) -> Option<ProcInfo> {
    if !ctx.proc_root.is_dir() {
        return find_process_ps(ctx);
    }
    let rd = std::fs::read_dir(&ctx.proc_root).ok()?;
    let mut pids: Vec<u32> = rd.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    pids.sort();
    for pid in pids {
        let dir = ctx.proc_root.join(pid.to_string());
        let comm = std::fs::read_to_string(dir.join("comm")).unwrap_or_default();
        let comm = comm.trim();
        if !NAMES.contains(&comm) {
            continue;
        }
        let args: Vec<String> = std::fs::read(dir.join("cmdline"))
            .unwrap_or_default()
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        // Вход (`--claude-login` и т. п.) — не сервер.
        if args.iter().any(|a| a.ends_with("-login") || a == "-h" || a == "--help") {
            continue;
        }
        let exe = std::fs::read_link(dir.join("exe")).ok().or_else(|| args.first().map(PathBuf::from));
        let cwd = std::fs::read_link(dir.join("cwd")).ok();
        let config = config_arg(args.get(1..).unwrap_or(&[])).map(|c| {
            let p = ctx.expand(&c);
            match (&cwd, p.is_relative()) {
                (Some(w), true) => w.join(p),
                _ => p,
            }
        });
        let config = config.or_else(|| cwd.map(|w| w.join("config.yaml")).filter(|p| p.is_file()));
        return Some(ProcInfo { pid, exe, config, supervised: false });
    }
    None
}

/// Программа: процесс, юнит, запомненная, папка панели, обычные места и PATH.
pub fn find_binary(ctx: &Ctx, state: &AdminState, proc_: Option<&ProcInfo>, unit: Option<&UnitInfo>) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    cands.extend(proc_.and_then(|p| p.exe.clone()));
    cands.extend(unit.and_then(|u| u.binary.clone()));
    cands.extend(state.binary.clone());
    let mut dirs = vec![ctx.install_dir(), ctx.home.join(".local/bin"), ctx.home.join("bin"), ctx.home.join("cliproxyapi"), ctx.home.join("CLIProxyAPI"), ctx.home.join("cli-proxy-api")];
    dirs.extend(ctx.path_dirs.iter().cloned());
    dirs.extend(["/usr/local/bin", "/usr/bin", "/opt/cliproxyapi", "/opt/CLIProxyAPI"].map(PathBuf::from));
    for d in dirs {
        for n in NAMES {
            cands.push(d.join(n));
        }
    }
    // `(deleted)` у exe процесса, которому подменили файл при обновлении.
    cands.into_iter().map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)"))).find(|p| is_exec(p))
}

/// Конфиг: из процесса, юнита, запомненный, `~/.cli-proxy-api/config.yaml`, рядом с программой.
pub fn find_config(ctx: &Ctx, state: &AdminState, proc_: Option<&ProcInfo>, unit: Option<&UnitInfo>, binary: Option<&Path>) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    cands.extend(proc_.and_then(|p| p.config.clone()));
    cands.extend(unit.and_then(|u| u.config.clone()));
    cands.extend(unit.and_then(|u| u.working_dir.as_ref().map(|w| w.join("config.yaml"))));
    cands.extend(state.config.clone());
    cands.push(ctx.home.join(".cli-proxy-api/config.yaml"));
    cands.extend(binary.and_then(Path::parent).map(|d| d.join("config.yaml")));
    cands.push(ctx.install_dir().join("config.yaml"));
    let first = cands.first().cloned();
    cands.into_iter().find(|p| p.is_file()).or(first.filter(|_| proc_.is_some() || unit.is_some()))
}

/// Версия и флаги входа из `-h` (печатает версию и список флагов, сервер не запускает).
pub async fn probe_binary(ctx: &Ctx, bin: &Path) -> (Option<String>, Vec<String>) {
    let Ok(o) = ctx.run(&bin.to_string_lossy(), &["-h"], Duration::from_secs(8)).await else { return (None, vec![]) };
    parse_help(&o.all())
}

pub fn parse_help(text: &str) -> (Option<String>, Vec<String>) {
    let ver = regex::Regex::new(r"CLIProxyAPI Version:\s*([^,\s]+)").unwrap();
    let flag = regex::Regex::new(r"(?m)^\s*-{1,2}([a-z0-9-]*login)\b").unwrap();
    let version = ver.captures(text).map(|c| c[1].to_string());
    let mut flags: Vec<String> = flag.captures_iter(text).map(|c| c[1].to_string()).filter(|f| f != "no-login").collect();
    flags.dedup();
    (version, flags)
}

/// Порт открыт (TCP).
pub async fn port_open(host: &str, port: u16) -> bool {
    let host = if host.is_empty() || host == "0.0.0.0" || host == "::" { "127.0.0.1" } else { host };
    tokio::time::timeout(Duration::from_millis(1500), tokio::net::TcpStream::connect((host, port))).await.is_ok_and(|r| r.is_ok())
}

pub async fn detect(ctx: &Ctx) -> Detected {
    let state = AdminState::load(ctx);
    let systemd = systemd_available(ctx).await;
    let mut units = find_units(ctx, &state);
    if systemd {
        fill_unit_state(ctx, &mut units).await;
    }
    if ctx.launchd {
        units.retain(|u| !u.managed);
        if let Some(u) = super::launchd::unit(ctx).await {
            units.insert(0, u);
        }
    }
    let mut process = find_process(ctx);
    let run_key = super::service::run_key_enabled(ctx).await;
    if let Some(p) = process.as_mut() {
        let agent_pid = units.iter().find(|u| u.managed).and_then(|u| u.main_pid).filter(|_| ctx.launchd);
        p.supervised = Some(p.pid) == state.supervised_pid || Some(p.pid) == agent_pid;
    }
    // Юнит, которым управлять; иначе — первый найденный (только для показа).
    let unit = units.iter().find(|u| u.managed).or(units.first()).cloned();
    let binary = find_binary(ctx, &state, process.as_ref(), unit.as_ref());
    let (version, login_flags) = match &binary {
        Some(b) => probe_binary(ctx, b).await,
        None => (None, vec![]),
    };
    let config = find_config(ctx, &state, process.as_ref(), unit.as_ref(), binary.as_deref());
    let mut d = Detected {
        binary,
        version,
        login_flags,
        config_exists: config.as_ref().is_some_and(|c| c.is_file()),
        config: config.clone(),
        host: "127.0.0.1".into(),
        port: 8317,
        systemd,
        launchd: ctx.launchd,
        units,
        process,
        keys_file: ctx.keys_file.clone(),
        install_dir: ctx.install_dir(),
        run_key,
        ..Default::default()
    };
    let keys = read_keys(ctx);
    let set = |k: &str| keys.get(k).is_some_and(|v| !v.is_empty());
    d.client_key = KeyState { in_file: set(CLIENT_KEY), in_env: ctx.env_keys.get(CLIENT_KEY).copied().unwrap_or(false) };
    d.management_key = KeyState { in_file: set(MANAGEMENT_KEY), in_env: ctx.env_keys.get(MANAGEMENT_KEY).copied().unwrap_or(false) };
    if let Some(text) = config.as_ref().and_then(|c| std::fs::read_to_string(c).ok()) {
        match y::parse(&text) {
            Ok(root) => {
                d.config_layout = Some(if y::is_v8(&root) { "v8" } else { "legacy" });
                let f = y::read_fields(&root);
                if let Some(p) = f.get("port").and_then(|v| v.as_u64()) {
                    d.port = p as u16;
                }
                if let Some(h) = f.get("host").and_then(|v| v.as_str()) {
                    d.host = h.to_string();
                }
                d.auth_dir = f.get("authDir").and_then(|v| v.as_str()).map(|s| ctx.expand(s));
                if let Some(ck) = keys.get(CLIENT_KEY).filter(|v| !v.is_empty()) {
                    d.client_key_in_config = Some(y::client_keys(&root).iter().any(|k| k == ck));
                }
                d.management_in_config = y::get(&root, y::path_for(&root, y::SECRET_V8, y::SECRET_LEGACY)).and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty());
            }
            Err(e) => d.config_error = Some(format!("{e:#}")),
        }
    }
    if d.auth_dir.is_none() && d.config_exists {
        d.auth_dir = Some(ctx.home.join(".cli-proxy-api"));
    }
    let local = if d.host.is_empty() || d.host == "0.0.0.0" || d.host == "::" { "127.0.0.1".to_string() } else { d.host.clone() };
    d.base_url = keys.get("CLIPROXY_BASE_URL").filter(|v| !v.is_empty()).map(|s| s.trim_end_matches('/').to_string()).unwrap_or_else(|| format!("http://{local}:{}", d.port));
    d.reachable = port_open(&d.host, d.port).await;
    d
}

/// Наш юнит уже есть и он чужой (без метки) — не перезаписывать.
pub fn our_unit_clobber_risk(ctx: &Ctx) -> Option<PathBuf> {
    let p = ctx.user_unit_dir().join(OUR_UNIT);
    std::fs::read_to_string(&p).ok().filter(|t| !t.contains(UNIT_MARK)).map(|_| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_parsing() {
        let text = "CLIProxyAPI Version: 6.9.1, Commit: abc, BuiltAt: x\nUsage of cli-proxy-api:\n  -antigravity-login\n    \tLogin\n  -claude-login\n  -codex-device-login\n  -codex-login\n  -config string\n  -no-browser\n";
        let (v, f) = parse_help(text);
        assert_eq!(v.as_deref(), Some("6.9.1"));
        assert_eq!(f, vec!["antigravity-login", "claude-login", "codex-device-login", "codex-login"]);
    }

    #[test]
    fn ps_parsing() {
        let list = "  101 /sbin/launchd\n 4242 /Users/u/.local/share/slvs/cliproxy/cli-proxy-api\n 77 /Users/u/My Apps/CLIProxyAPI\n 9 cli-proxy-api-old\n";
        assert_eq!(
            ps_proxy_pids(list),
            vec![(4242, "/Users/u/.local/share/slvs/cliproxy/cli-proxy-api".to_string()), (77, "/Users/u/My Apps/CLIProxyAPI".to_string())]
        );
        let exe = "/Users/u/My Apps/CLIProxyAPI";
        assert_eq!(ps_args(exe, "/Users/u/My Apps/CLIProxyAPI --config /Users/u/Мои файлы/config.yaml\n"), [exe, "--config", "/Users/u/Мои файлы/config.yaml"]);
        assert_eq!(config_arg(&ps_args(exe, "/Users/u/My Apps/CLIProxyAPI -config=/c.yaml")[1..]).as_deref(), Some("/c.yaml"));
        assert_eq!(ps_args("/x/cli-proxy-api", "/x/cli-proxy-api"), ["/x/cli-proxy-api"]);
    }

    #[test]
    fn unit_parsing() {
        let u = parse_unit(
            "cliproxyapi.service",
            None,
            "[Service]\nWorkingDirectory=/home/u/cliproxy\nExecStart=\"/home/u/cliproxy/cli-proxy-api\" --config config.yaml\n",
        );
        assert_eq!(u.binary, Some(PathBuf::from("/home/u/cliproxy/cli-proxy-api")));
        assert_eq!(u.config, Some(PathBuf::from("/home/u/cliproxy/config.yaml")));
        assert!(!u.ours);
        assert_eq!(config_arg(&["-config=/x.yaml".to_string()]).as_deref(), Some("/x.yaml"));
    }
}
