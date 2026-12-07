//! Процессы и окружение для сборки и нового приложения.

use super::*;

/// Жив ли процесс (зомби — нет).
pub fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
        let state = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next()).unwrap_or("");
        !matches!(state, "Z" | "X" | "")
    }
    // macOS: /proc нет — состояние процесса из ps (зомби — «Z»).
    #[cfg(not(target_os = "linux"))]
    {
        let Ok(out) = desk_claude::command::std_command("ps").args(["-o", "stat=", "-p", &pid.to_string()]).stderr(Stdio::null()).output() else { return false };
        let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
        out.status.success() && !state.is_empty() && !state.starts_with('Z')
    }
}

/// Переменные, которые AppImage ставит для своих библиотек: сборке и новому приложению они вредят
/// (после закрытия старого приложения его папка `/tmp/.mount_*` исчезает).
pub(super) const APPIMAGE_VARS: [&str; 16] = [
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
pub(super) const LIST_VARS: [&str; 3] = ["PATH", "XDG_DATA_DIRS", "XDG_CONFIG_DIRS"];

pub(super) fn push_unique(out: &mut Vec<String>, item: &str) {
    if !item.is_empty() && !out.iter().any(|x| x == item) {
        out.push(item.to_string());
    }
}

/// Окружение для сборки: без следов AppImage, `PATH` — из входной оболочки (там `~/.cargo/bin`,
/// node из nvm и т. п.; из меню KDE приложение получает урезанный `PATH`), плюс `~/.cargo/bin`
/// и `~/.local/bin` на всякий случай.
pub fn build_env(vars: impl IntoIterator<Item = (String, String)>, login_path: Option<&str>, home: &Path) -> Vec<(String, String)> {
    let vars: Vec<(String, String)> = vars.into_iter().collect();
    // Windows: AppImage и входной оболочки нет, а `PATH` там зовётся `Path` и делится `;` — как есть.
    if cfg!(windows) {
        return vars;
    }
    let appdir = vars.iter().find(|(k, _)| k == "APPDIR").map(|(_, v)| v.clone()).filter(|v| !v.is_empty());
    let from_appimage = |v: &str| appdir.as_deref().is_some_and(|a| v.contains(a)) || v.contains("/.mount_");
    let mut out = Vec::new();
    let mut current_path = String::new();
    for (k, v) in vars {
        if APPIMAGE_VARS.contains(&k.as_str()) || k.starts_with("APPIMAGE_") || k.starts_with("GST_PLUGIN") {
            continue;
        }
        // Режим отрисовки окна решает новое приложение само (`ui.renderMode`): унаследованный
        // WEBKIT_DISABLE_DMABUF_RENDERER иначе считался бы «заданным вручную» и после каждого
        // обновления держал бы окно на медленной отрисовке (~30 кадров/с вместо 60 на Wayland).
        if crate::render_mode::VARS.contains(&k.as_str()) {
            continue;
        }
        if k == "PATH" {
            current_path = v;
            continue;
        }
        if LIST_VARS.contains(&k.as_str()) {
            let kept: Vec<&str> = v.split(':').filter(|e| !e.is_empty() && !from_appimage(e)).collect();
            if !kept.is_empty() {
                out.push((k, kept.join(":")));
            }
            continue;
        }
        if from_appimage(&v) {
            continue;
        }
        out.push((k, v));
    }
    let mut path = Vec::new();
    for e in login_path.unwrap_or("").split(':') {
        push_unique(&mut path, e);
    }
    for dir in [home.join(".cargo/bin"), home.join(".local/bin")] {
        push_unique(&mut path, &dir.to_string_lossy());
    }
    for e in current_path.split(':').filter(|e| !from_appimage(e)) {
        push_unique(&mut path, e);
    }
    for e in ["/usr/local/bin", "/usr/bin", "/bin"] {
        push_unique(&mut path, e);
    }
    out.push(("PATH".into(), path.join(":")));
    out
}

pub(super) const ENV_MARK: &str = "__SLVS_ENV__ ";

/// Переменные тулчейнов, которые обычно задаются в `.zshrc`/`.bashrc` (rustup и cargo в нестандартной
/// папке, nvm, volta, pnpm, go, java). Из меню KDE приложение их не получает, и без них сборка падает
/// (например, «rustup could not choose a version of cargo»: `RUSTUP_HOME` указывал на другую папку).
pub(super) const LOGIN_VARS: [&str; 13] = [
    "PATH",
    "RUSTUP_HOME",
    "CARGO_HOME",
    "RUSTUP_TOOLCHAIN",
    "CARGO_TARGET_DIR",
    "NVM_DIR",
    "NVM_BIN",
    "VOLTA_HOME",
    "PNPM_HOME",
    "BUN_INSTALL",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
];

/// Ребёнок — лидер новой сессии и группы (`setsid`, pgid == pid): без управляющего терминала, так что
/// интерактивная оболочка и job control не ловят SIGTTOU/SIGTTIN, а группу по-прежнему гасят по pid.
pub(crate) fn new_session(cmd: &mut tokio::process::Command) {
    #[cfg(unix)]
    {
        extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: в pre_exec — только setsid(2), он async-signal-safe.
        unsafe {
            cmd.pre_exec(|| if setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Переменные `LOGIN_VARS` входной оболочки (`$SHELL -lic`): zsh/bash с `.zshrc`/`.bashrc`.
pub async fn login_shell_env(env: &[(String, String)]) -> Vec<(String, String)> {
    let shell = env.iter().find(|(k, _)| k == "SHELL").map(|(_, v)| v.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/bash".into());
    let script: String = LOGIN_VARS.iter().map(|k| format!("printf '\\n{ENV_MARK}{k}=%s\\n' \"${{{k}:-}}\"; ")).collect();
    let mut cmd = desk_claude::command::tokio_command(shell);
    cmd.args(["-lic", &script])
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // `-i` без своей сессии в фоновой группе терминала (панель из терминала, проверки ворот) ловит
    // SIGTTOU и стоит до таймаута — новая сессия без управляющего терминала.
    new_session(&mut cmd);
    let Some(child) = cmd.spawn().ok() else { return vec![] };
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output()).await else { return vec![] };
    parse_login_env(&String::from_utf8_lossy(&out.stdout))
}

pub(super) fn parse_login_env(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|l| l.strip_prefix(ENV_MARK))
        .filter_map(|kv| kv.split_once('='))
        .filter(|(k, v)| LOGIN_VARS.contains(k) && !v.is_empty())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Переменные входной оболочки (кроме `PATH`, его собирает [`build_env`]) поверх окружения сборки.
pub fn with_login_vars(mut env: Vec<(String, String)>, login: &[(String, String)]) -> Vec<(String, String)> {
    for (k, v) in login.iter().filter(|(k, _)| k != "PATH") {
        env.retain(|(ek, _)| ek != k);
        env.push((k.clone(), v.clone()));
    }
    env
}
