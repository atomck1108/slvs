//! Что куратор разрешает раз за разом, становится правилом проекта — с согласия владельца.
//!
//! Каждое решение куратора (`answer_permission`) пишется под нормализованным шаблоном запроса
//! ([`learn_pattern`]): инструмент, для Bash — префикс команды (`Bash(cargo test:*)`, `Bash(npm run lint)`),
//! для правок — папка внутри worktree (`Edit(<worktree>/src/**)`). Шаблон, разрешённый `suggestAfter`
//! раз (настройка проекта, по умолчанию 3; 0 — не предлагать) и ни разу не отклонённый, владелец видит
//! карточкой «Разрешать всегда: <шаблон>?» в «Ждут решения». Принятое — в `permissions.learned` проекта
//! (`permit_library/` применяет его до маршрута); «Не предлагать» — шаблон больше не предлагается.
//!
//! Никогда не предлагается: опасное (`Danger`), публикация (`permits::publishes`), пути вне папок
//! проекта, составные команды и шаблоны шире свидетельства (`Bash(*)`, одно `git`, `python`).
//! Счётчики — `DATA_DIR/board/permit-stats.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::approvals::{Approval, ApprovalKind, ApprovalState, Claim, DecideReply};
use crate::claude_api::ApprovalRequest;
use crate::Desk;

use super::permit_library::{self as lib, Scope};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stat {
    pub allows: u64,
    pub denies: u64,
    /// Владелец ответил «Не предлагать».
    #[serde(default)]
    pub dismissed: bool,
}

type Stats = BTreeMap<String, BTreeMap<String, Stat>>;

static LOCK: Mutex<()> = Mutex::new(());

fn stats_file(desk: &Desk) -> PathBuf {
    desk.board.data_dir().join("permit-stats.json")
}

fn read(path: &Path) -> Stats {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn update<R>(path: &Path, f: impl FnOnce(&mut Stats) -> R) -> R {
    let _g = LOCK.lock().unwrap();
    let mut s = read(path);
    let r = f(&mut s);
    if let Ok(t) = serde_json::to_string_pretty(&s) {
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
        if let Err(e) = std::fs::write(path, t) {
            tracing::warn!("не записать {}: {e}", path.display());
        }
    }
    r
}

const RUNNERS: [&str; 4] = ["npm run", "yarn run", "pnpm run", "bun run"];

/// Шаблон, под которым копится свидетельство; `None` — такое правилом не предлагается.
pub fn learn_pattern(req: &ApprovalRequest, scope: &Scope) -> Option<String> {
    if req.dangerous || super::permits::publishes(req) || matches!(req.tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode") {
        return None;
    }
    let pattern = match req.tool_name.as_str() {
        "Bash" => {
            if req.detail.chars().count() >= 2000 {
                return None;
            }
            let parts = desk_claude::rules::command_parts(&req.detail)?;
            let [part] = parts.as_slice() else { return None };
            if desk_claude::rules::never_remembered(part) || !lib::bash_paths_inside(part, scope) {
                return None;
            }
            let mut prefix = desk_claude::rules::command_prefix(part)?;
            if RUNNERS.contains(&prefix.as_str()) {
                let script = part.split_whitespace().skip(2).find(|w| !w.starts_with('-'))?;
                prefix = format!("{prefix} {script}");
            }
            if part == &prefix {
                format!("Bash({prefix})")
            } else {
                format!("Bash({prefix}:*)")
            }
        }
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
            let v: Value = serde_json::from_str(&req.detail).ok()?;
            let path = v["file_path"].as_str().or(v["notebook_path"].as_str())?;
            let rel = Path::new(path).strip_prefix(&scope.worktree).ok().filter(|_| !scope.worktree.is_empty())?;
            if rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                return None;
            }
            let tool = if req.tool_name == "MultiEdit" { "Edit" } else { req.tool_name.as_str() };
            let mut comps = rel.components();
            let first = comps.next()?.as_os_str().to_string_lossy().into_owned();
            if comps.next().is_some() {
                format!("{tool}(<worktree>/{first}/**)")
            } else {
                format!("{tool}(<worktree>/{first})")
            }
        }
        "WebFetch" => {
            let v: Value = serde_json::from_str(&req.detail).ok()?;
            let host = v["url"].as_str()?.split("://").nth(1)?.split(['/', '?', '#', ':']).next()?.to_lowercase();
            format!("WebFetch(domain:{host})")
        }
        t if t.starts_with("mcp__") => t.to_string(),
        _ => return None,
    };
    lib::parse(&pattern).ok()?;
    Some(lib::canonical(&pattern))
}

/// Id карточки предложения: один на проект и шаблон.
pub fn card_id(pid: &str, pattern: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (pid, pattern).hash(&mut h);
    format!("rule-{}-{:016x}", crate::uploads::safe_segment(pid), h.finish())
}

/// Решение куратора: в счётчики; при `suggestAfter` разрешениях без отказов — карточка владельцу.
pub async fn record(desk: &std::sync::Arc<Desk>, p: &super::permits::Pending, allow: bool) {
    let scope = lib::scope_of(desk, &p.request);
    let Some(pattern) = learn_pattern(&p.request, &scope) else { return };
    let perms = lib::project_perms(&desk.paths.data_dir, &p.project);
    let stat = update(&stats_file(desk), |s| {
        let st = s.entry(p.project.clone()).or_default().entry(pattern.clone()).or_default();
        if allow {
            st.allows += 1;
        } else {
            st.denies += 1;
        }
        st.clone()
    });
    if should_propose(&stat, perms.suggest_after) && !perms.learned.iter().any(|l| lib::canonical(l) == pattern) {
        if let Some(a) = propose(desk, &p.project, &p.project_name, &pattern, &stat) {
            push_card(desk, &a).await;
        }
    }
}

pub fn should_propose(st: &Stat, after: u64) -> bool {
    after > 0 && st.allows >= after && st.denies == 0 && !st.dismissed
}

/// Карточка правила — на телефон, как другие запросы: кнопки «Разрешать всегда» и «Не предлагать»
/// (`sw.js` шлёт их в `POST /api/approvals/:id/decide` как allow / deny).
pub async fn push_card(desk: &Desk, a: &Approval) {
    if desk.config().approvals.phone {
        desk.push.send_json(&crate::approvals::push_new_payload(a), None).await;
    }
}

fn propose(desk: &Desk, pid: &str, project_name: &str, pattern: &str, st: &Stat) -> Option<Approval> {
    let id = card_id(pid, pattern);
    if desk.approvals.get(&id).is_some_and(|a| a.state == ApprovalState::Pending) {
        return None;
    }
    let req = ApprovalRequest {
        request_id: id.clone(),
        session_id: String::new(),
        project_id: pid.into(),
        task_key: None,
        session_title: format!("куратор разрешил {} раз, отказов не было", st.allows),
        tool_name: "Разрешать всегда".into(),
        what: pattern.into(),
        url: format!("#/p/{pid}/settings"),
        tag: format!("rule:{pid}"),
        model: None,
        dangerous: false,
        detail: pattern.into(),
        ..Default::default()
    };
    let mut a = Approval::from_request(&req, project_name.to_string());
    a.kind = ApprovalKind::Rule;
    a.url = req.url.clone();
    a.agent = "куратор".into();
    let added = desk.approvals.add(a);
    if added.is_some() {
        tracing::info!("правило разрешений: предложено {pid}: {pattern}");
    }
    added
}

/// Ответ владельца на карточку «Разрешать всегда»: правило в проект или «не предлагать».
pub fn decide(desk: &Desk, id: &str, allow: bool, by: &str) -> Option<DecideReply> {
    let state = if allow { ApprovalState::Allowed } else { ApprovalState::Denied };
    let a = match desk.approvals.resolve(id, state, by) {
        Claim::Won(a) => a,
        Claim::Already(a) => return Some(a.reply_of(true)),
        Claim::NotFound => return None,
    };
    let pattern = a.summary.clone();
    if allow {
        if let Err(e) = lib::add_learned(&desk.paths.data_dir, &a.project_id, &pattern) {
            tracing::warn!("правило разрешений {pattern}: {e}");
        }
    } else {
        update(&stats_file(desk), |s| {
            s.entry(a.project_id.clone()).or_default().entry(pattern.clone()).or_default().dismissed = true;
        });
    }
    tracing::info!("правило разрешений {}: {pattern} — {}", a.project_id, if allow { "принято" } else { "не предлагать" });
    Some(a.reply_of(false))
}
