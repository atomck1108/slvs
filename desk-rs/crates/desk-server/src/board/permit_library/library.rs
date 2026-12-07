//! Вся библиотека: встроенные, свои и найденные в настройках Claude Code.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::seeded::{CAT_BUILD, CAT_DOCKER, CAT_FILES, CAT_GH, CAT_GIT, CAT_GLAB, CAT_MCP, CAT_NET, CAT_PUBLISH, CAT_READ, CAT_WEB};
use super::store::library_of;
use super::{canonical, parse, seeded, Entry, Risk};

/// Разрешения инструментов, которых больше нет: доска agtx убрана (своя доска, `mcp__slvs__`), её
/// записи в старых `settings*.json` в библиотеку не попадают (сами вызовы `mcp__agtx__*` запрещены).
pub const OBSOLETE_PREFIXES: [&str; 1] = ["mcp__agtx__"];

pub fn obsolete(pattern: &str) -> bool {
    OBSOLETE_PREFIXES.iter().any(|p| pattern.starts_with(p))
}

/// Вся библиотека: встроенные, свои и найденные в настройках Claude Code; без скрытых не фильтруется.
pub fn library(store: &Value, home: &Path, cwd_files: &[(String, PathBuf)]) -> (Vec<Entry>, Vec<String>) {
    let (custom, hidden) = library_of(store);
    let mut all = seeded();
    for c in custom {
        if !all.iter().any(|x| x.id == c.id) {
            all.push(c);
        }
    }
    // `allow` из настроек Claude Code — записями, которых ещё нет.
    let mut files: Vec<(String, PathBuf)> = vec![("~/.claude/settings.json".into(), home.join(".claude/settings.json"))];
    files.extend(cwd_files.iter().cloned());
    for (label, f) in files {
        for pat in settings_allow(&f) {
            let canon = canonical(&pat);
            if obsolete(&canon) || parse(&canon).is_err() || all.iter().any(|x| x.pattern == canon) {
                continue;
            }
            all.push(Entry {
                id: format!("cc:{canon}"),
                category: guess_category(&canon).into(),
                sub: String::new(),
                description: format!("из {label}"),
                risk: guess_risk(&canon),
                pattern: canon,
                source: label.clone(),
            });
        }
    }
    (all, hidden)
}

/// `permissions.allow` файла настроек Claude Code.
pub fn settings_allow(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["permissions"]["allow"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

pub(super) fn guess_category(pattern: &str) -> &'static str {
    let p = pattern;
    let has = |x: &str| p.starts_with(&format!("Bash({x}"));
    if has("git push") || has("gh pr create") || has("gh pr merge") || has("glab mr create") || has("glab mr merge") {
        CAT_PUBLISH
    } else if has("git") {
        CAT_GIT
    } else if has("gh ") {
        CAT_GH
    } else if has("glab") {
        CAT_GLAB
    } else if has("cargo") || has("npm") || has("yarn") || has("pnpm") || has("godot") || has("pytest") || has("make") || has("python") {
        CAT_BUILD
    } else if has("docker") {
        CAT_DOCKER
    } else if has("curl") || has("wget") {
        CAT_NET
    } else if p.starts_with("mcp__") {
        CAT_MCP
    } else if p.starts_with("Web") {
        CAT_WEB
    } else if p.starts_with("Edit") || p.starts_with("Write") {
        CAT_FILES
    } else {
        CAT_READ
    }
}

pub(super) fn guess_risk(pattern: &str) -> Risk {
    match guess_category(pattern) {
        CAT_PUBLISH => Risk::Publish,
        CAT_NET | CAT_WEB => Risk::Network,
        CAT_READ => Risk::Read,
        _ => Risk::Write,
    }
}
