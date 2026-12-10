//! Страница настроек: вид раздела «Разрешения» и правила чата.

use std::path::Path;

use serde_json::{json, Value};

use super::apply::{builtin_reason, cwd_settings_files, is_danger};
use super::library::{library, settings_allow};
use super::store::{project_entry, store_of};
use super::{ProjectPerms, CATEGORIES, DEFAULT_SUGGEST_AFTER};
use crate::app::ApiError;
use crate::config::GitPolicy;
use crate::Desk;

// ---------- страница настроек ----------

pub(super) fn err(status: u16, m: impl Into<String>) -> ApiError {
    ApiError::new(status, m)
}

/// Вид раздела «Разрешения» проекта.
pub fn view(desk: &Desk, pid: &str) -> Result<Value, ApiError> {
    let cfg = desk.config();
    let p = cfg.project(pid).ok_or_else(|| err(404, format!("Нет проекта «{pid}»")))?;
    let store = store_of(&desk.paths.data_dir);
    let perms = project_entry(&store, pid).map(ProjectPerms::from_entry).unwrap_or(ProjectPerms { suggest_after: DEFAULT_SUGGEST_AFTER, ..Default::default() });
    let home = desk.env.home();
    let (all, hidden) = library(&store, &home, &cwd_settings_files(desk));
    let user_allow = settings_allow(&home.join(".claude/settings.json"));
    let mut project_allow = settings_allow(&Path::new(&p.claude.cwd).join(".claude/settings.json"));
    project_allow.extend(settings_allow(&Path::new(&p.claude.cwd).join(".claude/settings.local.json")));
    let chat = chat_rules(desk, pid);
    let entries: Vec<Value> = all
        .iter()
        .map(|en| {
            let danger = is_danger(en, &home);
            let builtin = if danger.is_none() { builtin_reason(en, desk, pid, &user_allow, &project_allow, &chat) } else { None };
            let state = if danger.is_some() {
                "danger"
            } else if builtin.is_some() {
                "builtin"
            } else if perms.allow.contains(&en.id) {
                "on"
            } else {
                "off"
            };
            let mut v = serde_json::to_value(en).unwrap_or_default();
            v["state"] = json!(state);
            v["reason"] = json!(danger.or(builtin));
            v["hidden"] = json!(hidden.contains(&en.id));
            v["custom"] = json!(en.source == "custom" || en.source.starts_with("куратор"));
            v
        })
        .collect();
    Ok(json!({
        "projectId": pid,
        "git": if p.git == GitPolicy::Merge { "merge" } else { "ask" },
        "autonomy": p.autonomy,
        "categories": CATEGORIES,
        "categoryLabels": CATEGORIES.iter().map(|c| (c.to_string(), category_label(c, cfg.lang))).collect::<serde_json::Map<_, _>>(),
        "entries": entries,
        "learned": perms.learned,
        "suggestAfter": perms.suggest_after,
        "chatRules": { "bash": chat.bash, "tools": chat.tools },
        "stored": crate::project_store::store_shared(&desk.paths.data_dir).is_some(),
    }))
}

/// Подпись встроенной категории на языке панели (сама категория — ключ записи в библиотеке, по-русски).
fn category_label(cat: &str, lang: crate::i18n::Lang) -> Value {
    use super::{CAT_BUILD, CAT_DANGER, CAT_DB, CAT_FILES, CAT_GIT, CAT_MCP, CAT_NET, CAT_PKG, CAT_PUBLISH, CAT_READ, CAT_WEB};
    let en = match cat {
        CAT_READ => "Reading and search",
        CAT_FILES => "Files",
        CAT_GIT => "Git, local",
        CAT_PUBLISH => "Git publishing",
        CAT_BUILD => "Build and tests",
        CAT_PKG => "Packages",
        CAT_NET => "Network",
        CAT_DB => "Databases (read only)",
        CAT_MCP => "MCP servers",
        CAT_WEB => "Web search and pages",
        CAT_DANGER => "Dangerous (owner only)",
        other => other,
    };
    json!(lang.tr(cat, en))
}

/// Правила «Разрешать всегда» из чата (их держит менеджер сессий; без него — `permissions.json`).
pub fn chat_rules(desk: &Desk, pid: &str) -> desk_claude::rules::ProjectRules {
    desk.claude().chat_rules(pid).unwrap_or_else(|| desk_claude::rules::PermissionRules::new(desk.paths.data_dir.join("permissions.json")).list(pid))
}

/// Убрать правило из чата: `kind` — `bash` (часть команды) или `tools` (инструмент целиком).
pub fn forget_chat_rule(desk: &Desk, pid: &str, kind: &str, value: &str) -> Result<bool, ApiError> {
    use desk_claude::rules::RuleKind;
    let k = match kind {
        "bash" => RuleKind::Bash,
        "tools" | "tool" => RuleKind::Tools,
        _ => return Err(err(400, "kind: bash или tools")),
    };
    let before = chat_rules(desk, pid);
    let had = match k {
        RuleKind::Bash => before.bash.iter().any(|b| b == value),
        RuleKind::Tools => before.tools.iter().any(|t| t == value),
    };
    if !desk.claude().forget_chat_rule(pid, k, value) {
        desk_claude::rules::PermissionRules::new(desk.paths.data_dir.join("permissions.json")).forget(pid, k, value);
    }
    Ok(had)
}
