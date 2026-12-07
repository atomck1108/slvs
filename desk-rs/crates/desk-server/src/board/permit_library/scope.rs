//! Где проверять пути запроса и совпал ли вызов с шаблоном.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{Pat, Risk};
use crate::claude_api::ApprovalRequest;
use crate::Desk;

// ---------- проект: где и что ----------

/// Папки проекта для проверки путей: рабочая (первой) и остальные.
pub(super) fn project_dirs(desk: &Desk, pid: &str) -> Vec<String> {
    match desk.config().project(pid) {
        Some(p) => std::iter::once(p.claude.cwd.clone()).chain(p.claude.additional_directories.iter().cloned()).chain(p.repos.iter().cloned()).filter(|d| !d.is_empty()).collect(),
        None => vec![],
    }
}

/// Где проверять пути запроса.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// worktree задачи (у чата — рабочая папка проекта).
    pub worktree: String,
    pub project: Vec<String>,
    pub home: PathBuf,
}

pub(super) fn expand(glob: &str, scope: &Scope) -> Vec<String> {
    if let Some(rest) = glob.strip_prefix("<worktree>") {
        return vec![format!("{}{rest}", scope.worktree)];
    }
    if let Some(rest) = glob.strip_prefix("<project>") {
        return scope.project.iter().chain(std::iter::once(&scope.worktree)).map(|d| format!("{d}{rest}")).collect();
    }
    if let Some(rest) = glob.strip_prefix('~') {
        return vec![format!("{}{rest}", scope.home.display())];
    }
    vec![glob.to_string()]
}

fn glob_match(glob: &str, path: &str) -> bool {
    if path.split('/').any(|s| s == "..") {
        return false;
    }
    if let Some(dir) = glob.strip_suffix("/**") {
        return path.starts_with(&format!("{dir}/"));
    }
    if glob.contains('*') {
        let re = format!("^{}$", regex::escape(glob).replace(r"\*\*", ".*").replace(r"\*", "[^/]*"));
        return regex::Regex::new(&re).is_ok_and(|r| r.is_match(path));
    }
    glob == path
}

fn inside(path: &str, scope: &Scope) -> bool {
    let p = Path::new(path);
    let ok = |d: &str| !d.is_empty() && p.starts_with(d);
    ok(&scope.worktree)
        || scope.project.iter().any(|d| ok(d))
        || ["/tmp", "/dev/null", "/dev/stdout", "/dev/stderr"].iter().any(|d| p.starts_with(d))
        || [".cargo", ".cache", ".rustup", ".npm", ".yarn"].iter().any(|d| p.starts_with(scope.home.join(d)))
}

/// Пути в команде (`/…`, `~/…`, `--x=/…`) все внутри папок проекта.
pub fn bash_paths_inside(part: &str, scope: &Scope) -> bool {
    part.split_whitespace().all(|w| {
        let w = w.trim_matches(|c| c == '"' || c == '\'');
        let w = w.rsplit('=').next().unwrap_or(w);
        if let Some(rest) = w.strip_prefix("~/") {
            inside(&scope.home.join(rest).to_string_lossy(), scope)
        } else if w.starts_with('/') {
            !w.split('/').any(|s| s == "..") && inside(w, scope)
        } else {
            !w.starts_with("../") && !w.contains("/../")
        }
    })
}

fn input_of(req: &ApprovalRequest) -> Map<String, Value> {
    if req.tool_name == "Bash" {
        let mut m = Map::new();
        m.insert("command".into(), json!(req.detail));
        return m;
    }
    serde_json::from_str::<Value>(&req.detail).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// Совпал ли вызов с шаблоном.
fn pat_matches(pat: &Pat, tool: &str, input: &Map<String, Value>, scope: &Scope) -> bool {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    match pat {
        Pat::Tool(t) => tool == t || (t.starts_with("mcp__") && t.matches("__").count() == 1 && tool.starts_with(&format!("{t}__"))),
        Pat::Domain(d) => {
            tool == "WebFetch" && {
                let host = s("url").split("://").nth(1).unwrap_or("").split(['/', '?', '#', ':']).next().unwrap_or("").to_lowercase();
                host == *d || host.ends_with(&format!(".{d}"))
            }
        }
        Pat::Path { tool: t, glob } => {
            let same = t == tool || (t == "Edit" && tool == "MultiEdit");
            let path = [s("file_path"), s("notebook_path"), s("path")].into_iter().find(|p| !p.is_empty()).unwrap_or("");
            same && !path.is_empty() && expand(glob, scope).iter().any(|g| glob_match(g, path))
        }
        Pat::BashPrefix(_) | Pat::BashExact(_) => false,
    }
}

fn bash_part_matches(pat: &Pat, part: &str) -> bool {
    match pat {
        Pat::BashPrefix(p) => part == p || part.starts_with(&format!("{p} ")),
        Pat::BashExact(c) => part == c,
        _ => false,
    }
}

/// Шаблоны, которые разрешают вызов: для Bash — каждая часть команды совпала с каким-то шаблоном.
/// `None` — не покрыт.
pub fn covers<'a>(pats: &'a [(String, Pat, Risk)], req: &ApprovalRequest, scope: &Scope) -> Option<Vec<&'a str>> {
    if req.dangerous || matches!(req.tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode") {
        return None;
    }
    let usable: Vec<&(String, Pat, Risk)> = pats.iter().filter(|(_, _, r)| *r != Risk::Danger).collect();
    if req.tool_name == "Bash" {
        // Обрезанная команда (длиннее 2000 знаков) — не знаем её целиком.
        if req.detail.chars().count() >= 2000 {
            return None;
        }
        let parts = desk_claude::rules::command_parts(&req.detail)?;
        if parts.is_empty() {
            return None;
        }
        let mut used = Vec::new();
        for part in &parts {
            if !bash_paths_inside(part, scope) {
                return None;
            }
            let (p, _, _) = usable.iter().find(|(_, pat, _)| bash_part_matches(pat, part))?;
            used.push(p.as_str());
        }
        // Публикация — только шаблоном вида «публикация».
        if crate::board::permits::publishes(req) && !used.iter().any(|u| usable.iter().any(|(p, _, r)| p == u && *r == Risk::Publish)) {
            return None;
        }
        return Some(used);
    }
    let input = input_of(req);
    usable.iter().find(|(_, pat, _)| pat_matches(pat, &req.tool_name, &input, scope)).map(|(p, _, _)| vec![p.as_str()])
}
