use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::Env;

// ---------- имя папки проекта у Claude Code ----------

/// Папка Claude Code: `CLAUDE_CONFIG_DIR` или `~/.claude`.
pub fn claude_config_dir(env: &dyn Env) -> PathBuf {
    env.var("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| env.home().join(".claude"))
}

/// Имя папки транскриптов для `cwd` (как у Claude Code) — одна реализация с desk-claude.
pub use desk_claude::history::project_slug as encode_project_dir;

/// Папка транскриптов worktree: точное имя, потом путь без символических ссылок, потом (для
/// длинных путей, где хэш мог смениться между версиями) — по общему началу имени.
pub fn find_project_dir(projects: &Path, cwd: &str) -> Option<PathBuf> {
    let slug = encode_project_dir(cwd);
    let exact = projects.join(&slug);
    if exact.is_dir() {
        return Some(exact);
    }
    if let Ok(c) = std::fs::canonicalize(cwd) {
        let dir = projects.join(encode_project_dir(&c.to_string_lossy()));
        if dir.is_dir() {
            return Some(dir);
        }
    }
    if slug.len() > 200 {
        let prefix = format!("{}-", &slug[..200]);
        return std::fs::read_dir(projects)
            .ok()?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH))
            .map(|e| e.path());
    }
    None
}

/// Последняя сессия в папке (по mtime): после `/clear` (agtx делает его при переходе фазы)
/// Claude Code пишет новый файл.
pub fn latest_transcript(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .max_by_key(|(t, _)| *t)
        .map(|(_, p)| p)
}
