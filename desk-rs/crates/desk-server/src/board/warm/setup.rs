//! Подготовка worktree по настройке проекта `worktreeSetup` (запись проекта, на лету):
//!
//! ```json
//! "worktreeSetup": {
//!   "link": ["…"], "copy": ["config/config.yml"],
//!   "install": [{ "lock": "bun.lock", "run": "bun install --frozen-lockfile" }],
//!   "repos": { "server": { "copy": ["…"] } }
//! }
//! ```
//! `link`/`copy` — пути от корня репозитория, которых нет в git (игнорируемые: конфиги, `.env`), из
//! основной копии в worktree: ссылкой или копией. `install` — команда в папке lock-файла, только когда
//! lock-файл отличается от того, что был при прошлой попытке установки в этом worktree (сначала — от основной
//! копии, если её `node_modules` уже скопированы). У репозитория из `repos` каждое поле своё, иначе — общее.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::fsutil::{copy_capped, ignored};
use super::settings::WarmSettings;

pub const LIVE_KEY: &str = "worktreeSetup";
const INSTALLED: &str = "installed.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub lock: String,
    pub run: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeSetup {
    pub link: Vec<String>,
    pub copy: Vec<String>,
    pub install: Vec<Install>,
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default()
}

impl WorktreeSetup {
    pub fn from_entry(entry: &Value, repo: &str) -> WorktreeSetup {
        let all = entry.get(LIVE_KEY);
        let own = all.and_then(|s| s.get("repos")).and_then(|r| r.get(repo));
        let pick = |k: &str| own.and_then(|r| r.get(k)).or_else(|| all.and_then(|s| s.get(k)));
        let install = pick("install")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|i| Some(Install { lock: i.get("lock")?.as_str()?.trim().to_string(), run: i.get("run")?.as_str()?.trim().to_string() }))
                    .filter(|i| !i.lock.is_empty() && !i.run.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        WorktreeSetup { link: strings(pick("link")), copy: strings(pick("copy")), install }
    }

    pub fn is_empty(&self) -> bool {
        self.link.is_empty() && self.copy.is_empty() && self.install.is_empty()
    }
}

/// Настройка репозитория из хранилища проектов.
pub fn setup_for(data_dir: &Path, pid: &str, repo: &str) -> WorktreeSetup {
    crate::project_store::stored_project(data_dir, pid).map(|p| WorktreeSetup::from_entry(&p, repo)).unwrap_or_default()
}

/// Относительный путь без `..` и корня — иначе `None`.
pub fn safe_rel(p: &str) -> Option<PathBuf> {
    let p = PathBuf::from(p.trim().trim_start_matches("./"));
    let ok = !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
    ok.then_some(p)
}

fn hash(p: &Path) -> Option<String> {
    use sha2::Digest;
    let bytes = std::fs::read(p).ok()?;
    Some(format!("{:x}", sha2::Sha256::digest(&bytes)))
}

#[cfg(unix)]
fn symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(windows)]
fn symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::os::windows::fs::symlink_dir(src, dst)
    } else {
        std::os::windows::fs::symlink_file(src, dst)
    }
}

/// Нужна ли установка: lock-файл worktree не тот, что при прошлой установке. Записи нет — сравнение с
/// основной копией, если зависимости из неё уже в worktree (`deps_copied`).
pub fn install_needed(current: &str, recorded: Option<&str>, main: Option<&str>, deps_copied: bool) -> bool {
    match recorded {
        Some(r) => r != current,
        None => !(deps_copied && main == Some(current)),
    }
}

/// Ссылки, копии и установки по настройке. Повторный запуск ничего не делает заново.
pub async fn apply(setup: &WorktreeSetup, repo: &Path, wt: &Path, task_cache: &Path, s: &WarmSettings, env: &[(String, String)]) -> Vec<String> {
    let mut notes = Vec::new();
    for (rel, copy) in setup.link.iter().map(|r| (r, false)).chain(setup.copy.iter().map(|r| (r, true))) {
        let Some(p) = safe_rel(rel) else {
            notes.push(format!("worktreeSetup: путь «{rel}» пропущен — нужен путь от корня репозитория без `..`"));
            continue;
        };
        let (src, dst) = (repo.join(&p), wt.join(&p));
        if dst.symlink_metadata().is_ok() {
            continue;
        }
        if !src.exists() {
            notes.push(format!("{rel}: нет в основной копии {}", repo.display()));
            continue;
        }
        if !ignored(wt, &dst).await {
            notes.push(format!("{rel}: не перенесено — git не игнорирует этот путь (попал бы в коммит)"));
            continue;
        }
        let _ = std::fs::create_dir_all(dst.parent().unwrap_or(wt));
        let note = if !copy {
            match symlink(&src, &dst) {
                Ok(()) => format!("{rel}: ссылка на основную копию"),
                Err(e) => format!("{rel}: ссылка не создана: {e}"),
            }
        } else if src.is_dir() {
            copy_capped(&src, &dst, s.copy_budget()).await
        } else {
            match std::fs::copy(&src, &dst) {
                Ok(_) => format!("{rel}: скопировано из основной копии"),
                Err(e) => format!("{rel}: копия не удалась: {e}"),
            }
        };
        notes.push(note);
    }
    notes.extend(install(setup, repo, wt, task_cache, s, env).await);
    notes
}

async fn install(setup: &WorktreeSetup, repo: &Path, wt: &Path, task_cache: &Path, s: &WarmSettings, env: &[(String, String)]) -> Vec<String> {
    let mut notes = Vec::new();
    let file = task_cache.join(INSTALLED);
    let mut done: serde_json::Map<String, Value> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    for i in &setup.install {
        let Some(rel) = safe_rel(&i.lock) else { continue };
        let lock = wt.join(&rel);
        let Some(current) = hash(&lock) else { continue };
        let dir = lock.parent().unwrap_or(wt).to_path_buf();
        let deps_copied = dir.join("node_modules").exists();
        if !install_needed(&current, done.get(&i.lock).and_then(Value::as_str), hash(&repo.join(&rel)).as_deref(), deps_copied) {
            done.insert(i.lock.clone(), Value::String(current));
            continue;
        }
        let mut cmd = desk_claude::command::shell_command(&i.run);
        cmd.current_dir(&dir).stdin(std::process::Stdio::null()).kill_on_drop(true).envs(env.iter().map(|(k, v)| (k, v)));
        let t = std::time::Instant::now();
        // Неудача тоже записывается: до следующей смены lock-файла не повторяется (агент увидит и поставит сам).
        done.insert(i.lock.clone(), Value::String(current));
        match tokio::time::timeout(s.prepare_timeout, cmd.output()).await {
            Ok(Ok(out)) if out.status.success() => notes.push(format!("{}: «{}» за {:.1} с", i.lock, i.run, t.elapsed().as_secs_f64())),
            Ok(Ok(out)) => {
                let err = String::from_utf8_lossy(&out.stderr);
                notes.push(format!("{}: «{}» — код {}: {}", i.lock, i.run, out.status.code().unwrap_or(-1), super::super::quality::tail(err.trim(), 400)));
            }
            Ok(Err(e)) => notes.push(format!("{}: «{}» не запустилась: {e}", i.lock, i.run)),
            Err(_) => notes.push(format!("{}: «{}» — таймаут {} с", i.lock, i.run, s.prepare_timeout.as_secs())),
        }
    }
    if !setup.install.is_empty() {
        let _ = std::fs::create_dir_all(task_cache);
        let _ = std::fs::write(&file, Value::Object(done).to_string());
    }
    notes
}
