//! Окружение входной оболочки и ключи панели — одно место, где ищутся переменные.
//!
//! Из меню KDE (и из AppImage) панель получает урезанное окружение: нет `PATH` и переменных из
//! `.zshrc`/`.zprofile` (`~/.local/bin`, node из nvm, `REDMINE_API_KEY`, `GITLAB_TOKEN`…), зато есть
//! библиотеки AppImage (`LD_LIBRARY_PATH`, `/tmp/.mount_*`). Отсюда «сломанные» MCP-серверы (uvx/npx/node
//! не найдены или падают на чужих библиотеках) и «нет ключа Redmine».
//!
//! - [`LoginEnv`] — окружение входной оболочки (`$SHELL -lic 'env -0'`), снимается один раз в фоне
//!   (таймаут 10 с) и кэшируется; [`LoginEnv::refresh`] — снять заново. Пока не включено
//!   ([`LoginEnv::enable`], это делает сервер при старте), пусто — тесты и чужие программы оболочку не запускают.
//! - [`Resolver`] — переменная по порядку: `keys.env` панели (`DATA_DIR/keys.env`, 0600), окружение процесса,
//!   входная оболочка. Возвращает и источник (только имя, без значения).
//! - [`child_env`] — окружение для дочерних процессов (CLI Claude и его MCP-серверы): без следов AppImage,
//!   недостающие переменные и `PATH` — из входной оболочки.
//!
//! Значения не логируются.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use crate::command::PATH_SEP;

/// Файл ключей панели в папке данных.
pub const KEYS_FILE_NAME: &str = "keys.env";

/// Шаблон `keys.env`: всё закомментировано, пустые значения не считаются.
pub const KEYS_TEMPLATE: &str = "# S.L.V.S.: ключи для панели. Только для вас (0600), в git не кладите.
# Панель ищет переменную так: этот файл, окружение процесса, входная оболочка ($SHELL -lic, т.е. ~/.zshrc).
# Из меню KDE переменных из ~/.zshrc у приложения нет — поэтому ключи лучше держать здесь.
# Раскомментируйте нужное и нажмите «Проверить» в настройках проекта (⚙ → Redmine) или перезапустите панель.
# Значения со спецсимволами берите в одинарные кавычки.

# Redmine: «Моя учётная запись» → «Ключ доступа к API»
# REDMINE_API_KEY=
# REDMINE_URL=https://redmine.example.com

# Прочее, что панель читает из окружения
# GITLAB_TOKEN=
# GITHUB_TOKEN=
# CLIPROXY_CLIENT_KEY=
";

/// Переменные AppImage: дочерним процессам они вредят (чужие библиотеки, исчезающая `/tmp/.mount_*`).
pub const APPIMAGE_VARS: [&str; 16] = [
    "APPIMAGE",
    "APPDIR",
    "ARGV0",
    "OWD",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "GDK_PIXBUF_MODULE_FILE",
    "GDK_PIXBUF_MODULEDIR",
    "GIO_MODULE_DIR",
    "GIO_EXTRA_MODULES",
    "GTK_PATH",
    "GTK_EXE_PREFIX",
    "GTK_DATA_PREFIX",
    "GSETTINGS_SCHEMA_DIR",
    "PYTHONHOME",
    "PYTHONPATH",
];

const SESSION_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "TERM",
    "COLORTERM",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TTY",
    "GPG_TTY",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "SESSION_MANAGER",
    "DESKTOP_SESSION",
    "WINDOWID",
    "MAIL",
    "PS1",
    "PS2",
    "PS3",
    "PS4",
    "PROMPT",
    "RPROMPT",
    "LINES",
    "COLUMNS",
    "HISTFILE",
    "HISTSIZE",
    "SAVEHIST",
    "LS_COLORS",
    "LSCOLORS",
    "ZSH",
    "ZDOTDIR",
    "STARSHIP_SESSION_KEY",
];
const SESSION_PREFIXES: &[&str] =
    &["XDG_", "ZSH_", "P9K_", "_P9K", "POWERLEVEL9K_", "KONSOLE_", "KDE_", "LD_", "DESK_", "APPIMAGE", "GNOME_", "VTE_", "ITERM", "TMUX", "STY"];

/// Переменная сеанса или самой панели (`DESK_*`): из входной оболочки и `keys.env` не берётся.
pub fn is_session_var(name: &str) -> bool {
    SESSION_VARS.contains(&name) || APPIMAGE_VARS.contains(&name) || SESSION_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Не передаём CLI Claude из входной оболочки: учётку и папку Claude выбирает панель
/// (иначе `ANTHROPIC_BASE_URL` из `.zshrc` увёл бы запросы мимо CLIProxy).
fn child_denied(name: &str) -> bool {
    is_session_var(name) || name.starts_with("ANTHROPIC_") || name.starts_with("CLAUDE_") || matches!(name, "NODE_OPTIONS" | "DEBUG")
}

fn valid_name(k: &str) -> bool {
    let mut chars = k.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

// ---------- снимок входной оболочки ----------

const BEGIN: &str = "__SLVS_ENV_BEGIN__\n";
const END: &str = "\n__SLVS_ENV_END__";

/// Скрипт для `$SHELL -lic`: метки вокруг `env -0` (до них zsh может напечатать что угодно).
pub fn capture_script() -> String {
    format!("printf '\\n{}'; env -0; printf '{}\\n'", BEGIN.replace('\n', "\\n"), END.replace('\n', "\\n"))
}

/// Разбор вывода [`capture_script`]: `ИМЯ=значение` через NUL между метками.
pub fn parse_capture(out: &[u8]) -> Option<HashMap<String, String>> {
    let text = String::from_utf8_lossy(out);
    let start = text.find(BEGIN)? + BEGIN.len();
    let body = &text[start..];
    let body = &body[..body.rfind(END).unwrap_or(body.len())];
    let mut vars = HashMap::new();
    for entry in body.split('\0') {
        let Some((k, v)) = entry.split_once('=') else { continue };
        if valid_name(k) {
            vars.insert(k.to_string(), v.to_string());
        }
    }
    Some(vars)
}

/// Окружение без следов AppImage (переменные и элементы `PATH`-подобных списков из `/tmp/.mount_*`).
pub fn strip_appimage(vars: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let vars: Vec<(String, String)> = vars.into_iter().collect();
    let appdir = vars.iter().find(|(k, _)| k == "APPDIR").map(|(_, v)| v.trim_end_matches('/').to_string()).filter(|v| !v.is_empty());
    let from_appimage = |v: &str| appdir.as_deref().is_some_and(|a| v.contains(a)) || v.contains("/.mount_");
    let mut out = Vec::new();
    for (k, v) in vars {
        if APPIMAGE_VARS.contains(&k.as_str()) || k.starts_with("APPIMAGE_") || k.starts_with("GST_PLUGIN") {
            continue;
        }
        if matches!(k.as_str(), "PATH" | "XDG_DATA_DIRS" | "XDG_CONFIG_DIRS") {
            let kept: Vec<&str> = v.split(PATH_SEP).filter(|e| !e.is_empty() && !from_appimage(e)).collect();
            if !kept.is_empty() {
                out.push((k, kept.join(&PATH_SEP.to_string())));
            }
            continue;
        }
        if from_appimage(&v) {
            continue;
        }
        out.push((k, v));
    }
    out
}

/// Снять окружение входной оболочки. Ждёт метку конца (не конца вывода: демоны вроде gitstatusd
/// могут держать stdout открытым) или таймаут.
pub fn capture(shell: &Path, base_env: &[(String, String)], timeout: Duration) -> Result<HashMap<String, String>, String> {
    let mut cmd = Command::new(shell);
    cmd.args(["-lic", &capture_script()])
        .env_clear()
        .envs(base_env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("не запустить {}: {e}", shell.display()))?;
    let mut stdout = child.stdout.take().ok_or("нет stdout")?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = stdout.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let done = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break false;
        }
        match rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(chunk) => {
                out.extend_from_slice(&chunk);
                if String::from_utf8_lossy(&out).contains(END) {
                    break true;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break true,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    match parse_capture(&out) {
        Some(vars) => Ok(vars),
        None if !done => Err(format!("{} -lic не ответила за {} с", shell.display(), timeout.as_secs())),
        None => Err(format!("{} -lic не напечатала окружение", shell.display())),
    }
}

#[derive(Default)]
struct LoginState {
    vars: Option<Arc<HashMap<String, String>>>,
    running: bool,
    error: Option<String>,
    captured: Option<SystemTime>,
}

/// Состояние снимка — для диагностики (без значений).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginInfo {
    pub enabled: bool,
    pub shell: String,
    pub captured: bool,
    pub vars: usize,
    pub error: Option<String>,
}

/// Окружение входной оболочки, снятое один раз и закэшированное.
pub struct LoginEnv {
    shell: Option<PathBuf>,
    timeout: Duration,
    enabled: AtomicBool,
    state: Mutex<LoginState>,
    cv: Condvar,
}

static GLOBAL: OnceLock<Arc<LoginEnv>> = OnceLock::new();

/// Общий снимок процесса (выключен, пока сервер не вызовет [`LoginEnv::enable`]).
pub fn login() -> Arc<LoginEnv> {
    GLOBAL.get_or_init(|| Arc::new(LoginEnv::new(None, Duration::from_secs(10)))).clone()
}

impl LoginEnv {
    /// `shell: None` — `$SHELL` процесса, иначе `/bin/bash`.
    pub fn new(shell: Option<PathBuf>, timeout: Duration) -> LoginEnv {
        LoginEnv { shell, timeout, enabled: AtomicBool::new(false), state: Mutex::new(LoginState::default()), cv: Condvar::new() }
    }

    /// Готовый снимок (тесты, подделки).
    pub fn fixed(vars: HashMap<String, String>) -> LoginEnv {
        let env = LoginEnv::new(None, Duration::from_secs(1));
        env.enabled.store(true, Ordering::SeqCst);
        env.state.lock().unwrap().vars = Some(Arc::new(vars));
        env
    }

    pub fn enable(&self) {
        if std::env::var("DESK_LOGIN_ENV").as_deref() == Ok("0") || cfg!(windows) {
            return;
        }
        self.enabled.store(true, Ordering::SeqCst);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    fn shell(&self) -> PathBuf {
        self.shell.clone().unwrap_or_else(|| {
            std::env::var("SHELL").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/bin/bash"))
        })
    }

    fn run_capture(&self) {
        let base = strip_appimage(std::env::vars());
        let shell = self.shell();
        let started = Instant::now();
        let res = capture(&shell, &base, self.timeout);
        let mut st = self.state.lock().unwrap();
        st.running = false;
        match res {
            Ok(vars) => {
                tracing::info!("входная оболочка {}: {} переменных за {} мс", shell.display(), vars.len(), started.elapsed().as_millis());
                st.vars = Some(Arc::new(vars));
                st.error = None;
            }
            Err(e) => {
                tracing::warn!("входная оболочка: {e}");
                st.vars.get_or_insert_with(|| Arc::new(HashMap::new()));
                st.error = Some(e);
            }
        }
        st.captured = Some(SystemTime::now());
        self.cv.notify_all();
    }

    /// Снимок. `wait: false` — не ждать: если снимка ещё нет, он начинается в фоне, а ответ пустой.
    pub fn get(self: &Arc<Self>, wait: bool) -> Arc<HashMap<String, String>> {
        if !self.is_enabled() {
            return Arc::new(HashMap::new());
        }
        let mut st = self.state.lock().unwrap();
        if let Some(v) = &st.vars {
            return v.clone();
        }
        if !st.running {
            st.running = true;
            if !wait {
                drop(st);
                let me = self.clone();
                std::thread::spawn(move || me.run_capture());
                return Arc::new(HashMap::new());
            }
            drop(st);
            self.run_capture();
            return self.state.lock().unwrap().vars.clone().unwrap_or_default();
        }
        if !wait {
            return Arc::new(HashMap::new());
        }
        let limit = self.timeout + Duration::from_secs(2);
        let (st, _) = self.cv.wait_timeout_while(st, limit, |s| s.running).unwrap();
        st.vars.clone().unwrap_or_default()
    }

    /// Начать снимок в фоне (при старте сервера).
    pub fn warm(self: &Arc<Self>) {
        let _ = self.get(false);
    }

    /// Снять заново (кнопки «Проверить», «Импортировать»): подхватить правки `.zshrc`.
    pub fn refresh(self: &Arc<Self>) -> Arc<HashMap<String, String>> {
        if !self.is_enabled() {
            return Arc::new(HashMap::new());
        }
        {
            let mut st = self.state.lock().unwrap();
            if st.running {
                let limit = self.timeout + Duration::from_secs(2);
                let (st, _) = self.cv.wait_timeout_while(st, limit, |s| s.running).unwrap();
                return st.vars.clone().unwrap_or_default();
            }
            st.running = true;
        }
        self.run_capture();
        self.state.lock().unwrap().vars.clone().unwrap_or_default()
    }

    pub fn info(&self) -> LoginInfo {
        let st = self.state.lock().unwrap();
        LoginInfo {
            enabled: self.is_enabled(),
            shell: self.shell().display().to_string(),
            captured: st.captured.is_some(),
            vars: st.vars.as_ref().map(|v| v.len()).unwrap_or(0),
            error: st.error.clone(),
        }
    }
}

// ---------- поиск переменной ----------

/// Откуда взялась переменная.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    KeysFile,
    Process,
    LoginShell,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::KeysFile => "keys.env",
            Origin::Process => "окружение процесса",
            Origin::LoginShell => "входная оболочка (~/.zshrc)",
        }
    }
}

pub type ProcessLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// mtime и размер `keys.env`.
type KeysStamp = (SystemTime, u64);

/// `keys.env` → окружение процесса → входная оболочка.
pub struct Resolver {
    keys_file: Option<PathBuf>,
    login: Arc<LoginEnv>,
    process: ProcessLookup,
    /// Отпечаток `keys.env` (mtime и размер: две записи в один тик часов ФС дают тот же mtime) и разбор.
    keys_cache: Mutex<(Option<KeysStamp>, HashMap<String, String>)>,
}

impl Resolver {
    pub fn new(keys_file: Option<PathBuf>, login: Arc<LoginEnv>) -> Resolver {
        Resolver::with_process(keys_file, login, Box::new(|k| std::env::var(k).ok()))
    }

    pub fn with_process(keys_file: Option<PathBuf>, login: Arc<LoginEnv>, process: ProcessLookup) -> Resolver {
        Resolver { keys_file, login, process, keys_cache: Mutex::new((None, HashMap::new())) }
    }

    pub fn keys_file(&self) -> Option<&Path> {
        self.keys_file.as_deref()
    }

    pub fn login(&self) -> &Arc<LoginEnv> {
        &self.login
    }

    fn keys(&self) -> HashMap<String, String> {
        let Some(file) = &self.keys_file else { return HashMap::new() };
        let stamp = std::fs::metadata(file).and_then(|m| Ok((m.modified()?, m.len()))).ok();
        let mut cache = self.keys_cache.lock().unwrap();
        if stamp.is_none() {
            *cache = (None, HashMap::new());
        } else if cache.0 != stamp {
            *cache = (stamp, crate::cliproxy::parse_env_file(file));
        }
        cache.1.clone()
    }

    /// Значение и источник. `wait` — дождаться снимка входной оболочки, если его ещё нет.
    pub fn lookup(&self, name: &str, wait: bool) -> Option<(String, Origin)> {
        let nonempty = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if is_session_var(name) {
            return nonempty((self.process)(name)).map(|v| (v, Origin::Process));
        }
        if let Some(v) = nonempty(self.keys().get(name).cloned()) {
            return Some((v, Origin::KeysFile));
        }
        if let Some(v) = nonempty((self.process)(name)) {
            return Some((v, Origin::Process));
        }
        nonempty(self.login.get(wait).get(name).cloned()).map(|v| (v, Origin::LoginShell))
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.lookup(name, false).map(|(v, _)| v)
    }

    /// `PATH` входной оболочки (пусто, если снимка нет).
    pub fn login_path(&self, wait: bool) -> Option<String> {
        self.login.get(wait).get("PATH").cloned().filter(|s| !s.is_empty())
    }
}

// ---------- окружение дочерних процессов ----------

/// Где обычно лежат программы, которых нет в урезанном `PATH`.
pub fn extra_bin_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        [".local/bin", ".cargo/bin", "go/bin", ".bun/bin", ".deno/bin", ".volta/bin", ".npm-global/bin", ".local/share/pnpm", ".slvs-tools/node/bin"].iter().map(|d| home.join(d)).collect();
    // macOS: Homebrew (Apple Silicon и Intel) — из Finder и Launchpad PATH у приложения урезан.
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].into_iter().map(PathBuf::from));
    }
    // node из nvm: самая новая версия.
    if let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).filter(|p| p.is_dir()).collect();
        versions.sort();
        dirs.extend(versions.into_iter().rev().take(1));
    }
    dirs
}

/// Папки поиска программ: `PATH` входной оболочки, текущий `PATH`, обычные места, системные.
pub fn search_path(login_path: Option<&str>, current_path: Option<&str>, home: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |e: &str| {
        if !e.is_empty() && !e.contains("/.mount_") && !out.iter().any(|x| x == e) {
            out.push(e.to_string());
        }
    };
    for e in login_path.unwrap_or("").split(PATH_SEP) {
        push(e);
    }
    for e in current_path.unwrap_or("").split(PATH_SEP) {
        push(e);
    }
    for d in extra_bin_dirs(home) {
        push(&d.to_string_lossy());
    }
    if cfg!(unix) {
        for e in ["/usr/local/bin", "/usr/bin", "/bin"] {
            push(e);
        }
    }
    out
}

/// Программа по имени в папках (`name` с `/` — как есть, если файл есть; на Windows — и с `PATHEXT`).
pub fn which_in(name: &str, dirs: &[String]) -> Option<PathBuf> {
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        return crate::command::candidates(Path::new(name)).into_iter().find(|p| p.is_file());
    }
    dirs.iter().flat_map(|d| crate::command::candidates(&Path::new(d).join(name))).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    p.is_file()
}

/// Окружение для CLI Claude и его MCP-серверов: без следов AppImage, недостающие переменные из
/// входной оболочки (кроме учётки Claude и переменных сеанса), `PATH` — входной оболочки плюс текущий.
pub fn child_env(vars: impl IntoIterator<Item = (String, String)>, login: &HashMap<String, String>, home: &Path) -> Vec<(String, String)> {
    let mut env = strip_appimage(vars);
    let current_path = env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone());
    let mut extra: Vec<(&String, &String)> = login.iter().filter(|(k, v)| !v.is_empty() && !child_denied(k) && !env.iter().any(|(ek, _)| ek == *k)).collect();
    extra.sort();
    env.extend(extra.into_iter().map(|(k, v)| (k.clone(), v.clone())));
    let path = search_path(login.get("PATH").map(String::as_str), current_path.as_deref(), home).join(&PATH_SEP.to_string());
    env.retain(|(k, _)| k != "PATH");
    env.push(("PATH".into(), path));
    env
}

/// [`child_env`] от окружения процесса и общего снимка (ждёт снимок, если он ещё идёт).
pub fn process_child_env(vars: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    let login = login();
    if !login.is_enabled() {
        return strip_appimage(vars);
    }
    let snapshot = login.get(true);
    child_env(vars, &snapshot, &dirs::home_dir().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(k: &str, v: &str) -> (String, String) {
        (k.to_string(), v.to_string())
    }

    #[test]
    fn parses_capture_between_marks() {
        let out = b"motd\nhello\n__SLVS_ENV_BEGIN__\nA=1\0B=x=y\0MULTI=a\nb\0bad name=1\0\n__SLVS_ENV_END__\n";
        let v = parse_capture(out).unwrap();
        assert_eq!(v.get("A").map(String::as_str), Some("1"));
        assert_eq!(v.get("B").map(String::as_str), Some("x=y"));
        assert_eq!(v.get("MULTI").map(String::as_str), Some("a\nb"));
        assert!(!v.contains_key("bad name"));
        assert!(parse_capture(b"no marks").is_none());
    }

    #[cfg(unix)]
    fn fake_shell(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("fake-shell");
        // Пишет отдельный процесс, не тест: иначе fork соседнего теста успевает унаследовать наш
        // дескриптор записи, и запуск скрипта падает с ETXTBSY («Text file busy»).
        let ok = Command::new("sh")
            .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", body])
            .arg(&p)
            .status()
            .unwrap()
            .success();
        assert!(ok, "fake-shell не записан");
        p
    }

    #[cfg(unix)]
    #[test]
    fn captures_from_fake_login_shell() {
        let tmp = tempfile::tempdir().unwrap();
        // Как настоящая: «-lic скрипт», шум до меток, переменные из «.zshrc».
        let shell = fake_shell(tmp.path(), "echo noise; export REDMINE_API_KEY=k1 PATH=/opt/x/bin:/usr/bin; eval \"$2\"");
        let v = capture(&shell, &[kv("PATH", "/usr/bin:/bin")], Duration::from_secs(5)).unwrap();
        assert_eq!(v.get("REDMINE_API_KEY").map(String::as_str), Some("k1"));
        assert_eq!(v.get("PATH").map(String::as_str), Some("/opt/x/bin:/usr/bin"));
    }

    #[cfg(unix)]
    #[test]
    fn capture_times_out_on_hanging_shell() {
        let tmp = tempfile::tempdir().unwrap();
        let shell = fake_shell(tmp.path(), "sleep 5");
        let t = Instant::now();
        assert!(capture(&shell, &[kv("PATH", "/usr/bin:/bin")], Duration::from_millis(300)).is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[cfg(unix)]
    #[test]
    fn login_env_caches_and_refreshes() {
        let tmp = tempfile::tempdir().unwrap();
        let counter = tmp.path().join("n");
        let shell = fake_shell(tmp.path(), &format!("echo x >> {}; export N=$(wc -l < {}); eval \"$2\"", counter.display(), counter.display()));
        let login = Arc::new(LoginEnv::new(Some(shell), Duration::from_secs(5)));
        assert!(login.get(true).is_empty(), "выключено — оболочка не запускается");
        login.enabled.store(true, Ordering::SeqCst);
        assert_eq!(login.get(true).get("N").map(|s| s.trim().to_string()).as_deref(), Some("1"));
        assert_eq!(login.get(true).get("N").map(|s| s.trim().to_string()).as_deref(), Some("1"), "второй раз — из кэша");
        assert_eq!(login.refresh().get("N").map(|s| s.trim().to_string()).as_deref(), Some("2"));
        assert!(login.info().captured);
    }

    #[test]
    fn resolver_order_keys_process_login() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = tmp.path().join("keys.env");
        std::fs::write(&keys, "# REDMINE_URL=commented\nREDMINE_API_KEY='from-file'\nEMPTY=\n").unwrap();
        let login = Arc::new(LoginEnv::fixed(HashMap::from([
            ("REDMINE_API_KEY".to_string(), "from-login".to_string()),
            ("GITLAB_TOKEN".to_string(), "gl-login".to_string()),
            ("EMPTY".to_string(), "login-empty".to_string()),
            ("PATH".to_string(), "/login/bin".to_string()),
            ("DESK_PORT".to_string(), "1".to_string()),
        ])));
        let process: HashMap<String, String> =
            HashMap::from([("REDMINE_API_KEY".into(), "from-proc".into()), ("GITHUB_TOKEN".into(), "gh-proc".into()), ("GITLAB_TOKEN".into(), " ".into())]);
        let r = Resolver::with_process(Some(keys.clone()), login, Box::new(move |k| process.get(k).cloned()));
        assert_eq!(r.lookup("REDMINE_API_KEY", false), Some(("from-file".into(), Origin::KeysFile)));
        assert_eq!(r.lookup("GITHUB_TOKEN", false), Some(("gh-proc".into(), Origin::Process)));
        assert_eq!(r.lookup("GITLAB_TOKEN", false), Some(("gl-login".into(), Origin::LoginShell)), "пробел в процессе — как пусто");
        assert_eq!(r.lookup("EMPTY", false), Some(("login-empty".into(), Origin::LoginShell)));
        assert_eq!(r.lookup("REDMINE_URL", false), None);
        assert_eq!(r.lookup("PATH", false), None, "PATH и DESK_* — только из процесса");
        assert_eq!(r.lookup("DESK_PORT", false), None);
        // Правка файла подхватывается без перезапуска.
        std::fs::write(&keys, "REDMINE_URL=https://r.example\n").unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        let f = std::fs::File::options().write(true).open(&keys).unwrap();
        f.set_modified(later).unwrap();
        assert_eq!(r.lookup("REDMINE_URL", false).map(|x| x.1), Some(Origin::KeysFile));
        assert_eq!(r.lookup("REDMINE_API_KEY", false).map(|x| x.1), Some(Origin::Process));
    }

    #[test]
    fn child_env_strips_appimage_and_merges_login() {
        let tmp = tempfile::tempdir().unwrap();
        let vars = vec![
            kv("APPDIR", "/tmp/.mount_SLVSab"),
            kv("LD_LIBRARY_PATH", "/tmp/.mount_SLVSab/usr/lib"),
            kv("PATH", "/tmp/.mount_SLVSab/usr/bin:/usr/bin"),
            kv("GITHUB_TOKEN", "proc"),
            kv("ANTHROPIC_BASE_URL", "http://127.0.0.1:8317"),
        ];
        let login = HashMap::from([
            ("PATH".to_string(), "/home/u/.nvm/versions/node/v22/bin:/usr/bin".to_string()),
            ("GITHUB_TOKEN".to_string(), "login".to_string()),
            ("GITLAB_TOKEN".to_string(), "gl".to_string()),
            ("ANTHROPIC_API_KEY".to_string(), "sk-other".to_string()),
            ("CLAUDE_CONFIG_DIR".to_string(), "/x".to_string()),
            ("SHLVL".to_string(), "2".to_string()),
        ]);
        let env = child_env(vars, &login, tmp.path());
        let get = |k: &str| env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.clone());
        assert_eq!(get("APPDIR"), None);
        assert_eq!(get("LD_LIBRARY_PATH"), None);
        assert_eq!(get("GITHUB_TOKEN").as_deref(), Some("proc"), "своё не перебивается");
        assert_eq!(get("GITLAB_TOKEN").as_deref(), Some("gl"));
        assert_eq!(get("ANTHROPIC_API_KEY"), None, "учётку Claude выбирает панель");
        assert_eq!(get("ANTHROPIC_BASE_URL").as_deref(), Some("http://127.0.0.1:8317"));
        assert_eq!(get("CLAUDE_CONFIG_DIR"), None);
        assert_eq!(get("SHLVL"), None);
        let path = get("PATH").unwrap();
        assert!(path.starts_with("/home/u/.nvm/versions/node/v22/bin:/usr/bin:"), "{path}");
        assert!(!path.contains(".mount_"));
        assert!(path.contains(&tmp.path().join(".local/bin").to_string_lossy().into_owned()));
    }

    #[cfg(unix)]
    #[test]
    fn which_finds_executables_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("uvx"), "").unwrap();
        std::fs::write(b.join("uvx"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(b.join("uvx"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let dirs = vec![a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned()];
        assert_eq!(which_in("uvx", &dirs), Some(b.join("uvx")));
        assert_eq!(which_in("nope", &dirs), None);
    }
}
