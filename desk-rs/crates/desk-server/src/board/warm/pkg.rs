use std::path::Path;

use super::plan::top_dirs;

// ---------- общие кэши пакетов, node_modules, reflink ----------

/// Переменные общих кэшей пакетов: (переменная, менеджер, файлы, по которым он узнаётся).
/// `CARGO_HOME` не задаётся: реестр cargo и так общий (`~/.cargo`), а свой `CARGO_HOME` потерял бы
/// `~/.cargo/bin` и настройки владельца.
pub const PKG_CACHES: [(&str, &str, &[&str]); 4] = [
    ("YARN_CACHE_FOLDER", "yarn", &["yarn.lock"]),
    ("npm_config_cache", "npm", &["package-lock.json"]),
    ("PNPM_STORE_DIR", "pnpm", &["pnpm-lock.yaml"]),
    ("PIP_CACHE_DIR", "pip", &["requirements.txt", "pyproject.toml", "setup.py"]),
];

/// Общие кэши менеджеров репозитория по lock-файлам (корень и папки первого уровня).
pub(super) fn used_caches(repo: &Path) -> Vec<&'static (&'static str, &'static str, &'static [&'static str])> {
    let dirs = top_dirs(repo);
    PKG_CACHES.iter().filter(|(_, _, files)| dirs.iter().any(|d| files.iter().any(|f| repo.join(d).join(f).exists()))).collect()
}

/// Менеджеры пакетов репозитория по lock-файлам (корень и папки первого уровня).
pub fn package_managers(repo: &Path) -> Vec<&'static str> {
    used_caches(repo).into_iter().map(|(_, pm, _)| *pm).collect()
}

/// Папка кэша менеджера, которой он пользуется сейчас (`yarn cache dir` и т. п.): тёплый кэш
/// владельца, а не новый пустой. `None` — менеджера нет.
pub fn tool_cache_dir(pm: &str) -> Option<String> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<String>>>> = std::sync::OnceLock::new();
    let mut m = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    m.entry(pm.to_string())
        .or_insert_with(|| {
            let (prog, args): (&str, &[&str]) = match pm {
                "yarn" => ("yarn", &["cache", "dir"]),
                "npm" => ("npm", &["config", "get", "cache"]),
                "pnpm" => ("pnpm", &["store", "path"]),
                "pip" => ("pip", &["cache", "dir"]),
                _ => return None,
            };
            let out = desk_claude::command::std_command(prog).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success())?;
            let dir = String::from_utf8_lossy(&out.stdout).lines().last()?.trim().to_string();
            // yarn 1 отвечает папкой версии кэша (`…/yarn/v6`), переменная — её родитель.
            let dir = if pm == "yarn" { Path::new(&dir).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or(dir) } else { dir };
            dir.starts_with('/').then_some(dir)
        })
        .clone()
}

/// Окружение общих кэшей пакетов для менеджеров репозитория: папки, которыми менеджеры пользуются
/// и так (общие для всех worktree), — явно, чтобы песочница автономии пустила агента писать в них.
/// Переменную, заданную владельцем, не трогаем.
pub fn pkg_cache_env(repo: &Path, owner: &dyn Fn(&str) -> Option<String>, cache_dir: &dyn Fn(&str) -> Option<String>) -> (Vec<(String, String)>, Vec<String>) {
    let mut env = Vec::new();
    let mut notes = Vec::new();
    for (var, pm, _) in used_caches(repo) {
        if let Some(v) = owner(var).filter(|v| !v.trim().is_empty()) {
            notes.push(format!("{pm}: {var} задан владельцем ({v}) — остаётся"));
            continue;
        }
        if let Some(dir) = cache_dir(pm) {
            let _ = std::fs::create_dir_all(&dir);
            env.push((var.to_string(), dir));
        }
    }
    (env, notes)
}
