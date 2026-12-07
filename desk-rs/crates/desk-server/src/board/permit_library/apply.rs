//! Применение библиотеки: опасное, уже разрешённое панелью, включённые шаблоны, автоматическое разрешение.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::library::{guess_risk, library};
use super::scope::{covers, expand, project_dirs, Scope};
use super::store::{project_entry, store_of};
use super::{canonical, parse, Entry, Pat, ProjectPerms, Risk};
use crate::claude_api::{ApprovalRequest, PermissionAnswer};
use crate::config::GitPolicy;
use crate::Desk;

/// Образец вызова по шаблону — чтобы спросить у правил автономии, как они его видят.
fn sample(pat: &Pat, roots: &[String], home: &Path) -> (String, Map<String, Value>) {
    let scope = Scope { worktree: roots.first().cloned().unwrap_or_default(), project: roots.to_vec(), home: home.to_path_buf() };
    let mut m = Map::new();
    match pat {
        Pat::BashPrefix(c) | Pat::BashExact(c) => {
            m.insert("command".into(), json!(c));
            ("Bash".into(), m)
        }
        Pat::Path { tool, glob } => {
            let g = expand(glob, &scope).into_iter().next().unwrap_or_default();
            let path = g.replace("/**", "/x.txt").replace('*', "x");
            m.insert(if tool == "Grep" || tool == "Glob" { "path" } else { "file_path" }.into(), json!(path));
            (tool.clone(), m)
        }
        Pat::Domain(d) => {
            m.insert("url".into(), json!(format!("https://{d}/")));
            ("WebFetch".into(), m)
        }
        Pat::Tool(t) => (if t.starts_with("mcp__") && t.matches("__").count() == 1 { format!("{t}__x") } else { t.clone() }, m),
    }
}

/// Опасно по правилам автономии (или помечено опасным): такую запись не включить.
pub fn is_danger(entry: &Entry, home: &Path) -> Option<String> {
    if entry.risk == Risk::Danger {
        return Some("опасное: решает только владелец, правилом не разрешается".into());
    }
    let pat = parse(&entry.pattern).ok()?;
    let roots = vec!["/srv/slvs-sample/project".to_string()];
    let (tool, input) = sample(&pat, &roots, home);
    let t = desk_claude::autonomy::Trusted::new(&roots, home.to_path_buf()).with_git_merge(true);
    (t.verdict(&tool, &input) == desk_claude::autonomy::Verdict::Danger).then(|| "правила автономии считают это опасным".into())
}

/// Уже разрешено самой панелью у этого проекта: почему (запись показывается отмеченной и не снимается).
pub(super) fn builtin_reason(entry: &Entry, desk: &Desk, pid: &str, user_allow: &[String], project_allow: &[String], chat: &desk_claude::rules::ProjectRules) -> Option<String> {
    let cfg = desk.config();
    let p = cfg.project(pid)?;
    let pat = parse(&entry.pattern).ok()?;
    if entry.source == "git-merge" && p.git == GitPolicy::Merge {
        return Some("git: merge — пресет панели".into());
    }
    if entry.source == "task" && crate::board::project_ctx(&desk.config(), pid).is_some() {
        return Some("агентам задач доски — всегда".into());
    }
    if p.autonomy && entry.risk != Risk::Publish {
        let roots = project_dirs(desk, pid);
        let (tool, input) = sample(&pat, &roots, &desk.env.home());
        let t = desk_claude::autonomy::Trusted::new(&roots, desk.env.home()).with_git_merge(p.git == GitPolicy::Merge);
        if t.verdict(&tool, &input) == desk_claude::autonomy::Verdict::Allow {
            return Some("автономия проекта («в рамках проекта — без вопросов»)".into());
        }
    }
    if user_allow.iter().any(|a| canonical(a) == entry.pattern) {
        return Some("~/.claude/settings.json".into());
    }
    if project_allow.iter().any(|a| canonical(a) == entry.pattern) {
        return Some(".claude/settings*.json проекта".into());
    }
    let chat_hit = match &pat {
        Pat::BashPrefix(c) => chat.bash.iter().any(|b| b == c),
        Pat::Tool(t) => chat.tools.iter().any(|x| x == t),
        _ => false,
    };
    chat_hit.then(|| "«Разрешать всегда» из чата".into())
}

pub(super) fn cwd_settings_files(desk: &Desk) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for pid in desk.config().project_ids() {
        if let Some(p) = desk.config().project(&pid) {
            for f in ["settings.json", "settings.local.json"] {
                out.push((format!("{}/.claude/{f}", p.name), Path::new(&p.claude.cwd).join(".claude").join(f)));
            }
        }
    }
    out
}

/// Шаблоны, включённые у проекта: записи библиотеки и выученные правила.
pub fn enabled_patterns(desk: &Desk, pid: &str) -> Vec<(String, Pat, Risk)> {
    let store = store_of(&desk.paths.data_dir);
    let perms = project_entry(&store, pid).map(ProjectPerms::from_entry).unwrap_or_default();
    let (all, _) = library(&store, &desk.env.home(), &[]);
    let home = desk.env.home();
    let mut out: Vec<(String, Pat, Risk)> = Vec::new();
    for id in &perms.allow {
        if let Some(en) = all.iter().find(|x| &x.id == id) {
            if is_danger(en, &home).is_none() {
                if let Ok(p) = parse(&en.pattern) {
                    out.push((en.pattern.clone(), p, en.risk));
                }
            }
        }
    }
    for l in &perms.learned {
        // Выученное правило публикацию не покрывает никогда.
        if let (Ok(p), r) = (parse(l), guess_risk(l)) {
            if r != Risk::Publish {
                out.push((canonical(l), p, r));
            }
        }
    }
    out
}

/// Где проверять пути запроса этого проекта.
pub fn scope_of(desk: &Desk, req: &ApprovalRequest) -> Scope {
    let project = project_dirs(desk, &req.project_id);
    let task_wt = crate::board::session::task_of_key(req.task_key.as_deref()).and_then(|t| desk.board.get(&req.project_id).tasks.iter().find(|x| x.id == t).and_then(|x| x.worktree.clone()));
    Scope { worktree: task_wt.or_else(|| project.first().cloned()).unwrap_or_default(), project, home: desk.env.home() }
}

/// Перед маршрутом: запрос, покрытый включённой записью или выученным правилом, разрешается сразу.
pub async fn auto_allow(desk: &std::sync::Arc<Desk>, req: &ApprovalRequest) -> bool {
    let pats = enabled_patterns(desk, &req.project_id);
    if pats.is_empty() {
        return false;
    }
    let scope = scope_of(desk, req);
    let Some(used) = covers(&pats, req, &scope) else { return false };
    let answer = PermissionAnswer::Allow { remember: None, answers: None, mode: None };
    if let Err(e) = desk.claude().answer(&req.session_id, &req.request_id, answer).await {
        tracing::info!("правило разрешений: запрос {} уже не ждёт: {e}", req.request_id);
        return false;
    }
    let text = format!("разрешено правилом {}: {}", used.join(", "), req.what);
    tracing::info!("permit-rule {}: {text}", req.project_id);
    if let Some(t) = crate::board::session::task_of_key(req.task_key.as_deref()) {
        desk.board.log(&req.project_id, t, "permit-rule", &text);
    }
    true
}

/// Записи-инструменты без путей и команд — в `allowedTools` новых сессий проекта.
pub fn extend_allowed(desk: &Desk, pid: &str, allowed: &mut Vec<String>) {
    for (p, pat, risk) in enabled_patterns(desk, pid) {
        if matches!(pat, Pat::Tool(_) | Pat::Domain(_)) && matches!(risk, Risk::Read | Risk::Network) && !allowed.contains(&p) {
            allowed.push(p);
        }
    }
}
