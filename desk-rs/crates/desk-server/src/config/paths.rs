use std::path::{Component, Path, PathBuf};

use super::*;

/// Лексическая нормализация пути, как `path.resolve` (без обращения к диску).
pub fn normalize(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")).join(path)
    };
    let mut out = PathBuf::new();
    for c in absolute.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn expand_home(p: &str, home: &Path) -> PathBuf {
    if p == "~" {
        home.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        home.join(rest)
    } else {
        PathBuf::from(p)
    }
}

pub fn resolve_path(p: &str, home: &Path) -> String {
    path_string(&normalize(&expand_home(p, home)))
}

pub fn path_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Папка настроек пользователя — та же, что `app.getPath('appData')` у Electron.
pub fn app_data_dir(env: &dyn Env) -> PathBuf {
    if cfg!(windows) {
        return env
            .var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| env.home().join("AppData").join("Roaming"));
    }
    if cfg!(target_os = "macos") {
        return env.home().join("Library").join("Application Support");
    }
    match env.var("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => env.home().join(".config"),
    }
}

/// Папка данных в `<appData>`: `~/.config/slvs`, `%APPDATA%\\slvs`.
pub const DATA_DIR_NAME: &str = "slvs";

/// `DATA_DIR`: `DESK_DATA_DIR` или `<appData>/slvs` (создаётся при первом обращении).
pub fn data_dir(env: &dyn Env) -> PathBuf {
    if let Some(dir) = env.var("DESK_DATA_DIR") {
        return normalize(&PathBuf::from(dir));
    }
    let dir = app_data_dir(env).join(DATA_DIR_NAME);
    crate::ext::prepare_data_dir(&dir);
    normalize(&dir)
}

/// Корень панели: `DESK_ROOT`, иначе ближайшая вверх от текущей папки или бинарника папка с
/// `desk.config.json` (или её подпапка `workspaCE`).
pub fn find_desk_root(env: &dyn Env) -> PathBuf {
    if let Some(root) = env.var("DESK_ROOT") {
        return normalize(&expand_home(&root, &env.home()));
    }
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            starts.push(dir.to_path_buf());
        }
    }
    for start in &starts {
        for dir in start.ancestors() {
            if dir.join("desk.config.json").is_file() && dir.join("web").is_dir() {
                return dir.to_path_buf();
            }
            let ws = dir.join("workspaCE");
            if ws.join("desk.config.json").is_file() {
                return ws;
            }
        }
    }
    // Нет папки панели (AppImage): данные — в DATA_DIR, конфиг — встроенный.
    data_dir(env)
}

impl Paths {
    pub fn detect(env: &dyn Env) -> Paths {
        let desk_root = find_desk_root(env);
        let web_dist = env
            .var("DESK_WEB_DIST")
            .map(|p| normalize(&expand_home(&p, &env.home())))
            .unwrap_or_else(|| desk_root.join("web").join("dist"));
        Paths { desk_root, data_dir: data_dir(env), web_dist }
    }
}
