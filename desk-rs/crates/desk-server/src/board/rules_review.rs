//! Куратор читает правила репозиториев: при первом знакомстве с репозиторием и когда файлы правил
//! поменялись (CLAUDE.md, AGENTS.md, `.cursor/rules`, `.claude/skills/**`, `.claude/commands`,
//! commitlint, хуки, CONTRIBUTING, шаблоны PR). Панель не полагается только на свои эвристики
//! (`conventions/`): куратор сам решает, когда какой скилл и какое правило применять, и пишет это
//! инструментом `set_repo_rules`.
//!
//! - Отпечаток файлов правил у каждого репозитория; проверенный — в `rulesState.reviewed.<репо>`
//!   записи проекта. Проверка — при запуске сессий, после слияний в базу и по таймеру.
//! - Все изменившиеся репозитории проекта — одной заметкой куратору, один раз на изменение
//!   (`rulesState.pending.<репо>`). Куратор на паузе или упёрся в пределы — отложить, таймер повторит.
//! - `rulesReview.model` (владелец): дешёвая модель через CLIProxy разово вместо куратора.
//! - Журнал — `rulesState.log` (вид `rules`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::anyhow;
use serde_json::{json, Map, Value};

use crate::Desk;

use super::conventions::{self, FIELDS, STATE_KEY};
use super::memory::Agent;
use super::{store, Caller, Role};

/// Настройки владельца: `{ "model": "" }`.
pub const REVIEW_KEY: &str = "rulesReview";
pub const TOOL: &str = "set_repo_rules";
const LOG_KEEP: usize = 30;
const EVERY: Duration = Duration::from_secs(10 * 60);
const FILE_CHARS: usize = 6000;

/// Изменения файлов правил одного репозитория.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub repo: String,
    pub path: String,
    pub sig: String,
    pub files: Vec<(String, String, usize)>,
    /// Строки заметки: «CLAUDE.md — изменён, строк 40 → 52».
    pub lines: Vec<String>,
    pub initial: bool,
}

fn state(entry: &Value) -> &Value {
    &entry[STATE_KEY]
}

/// Что поменялось с прошлой проверки куратором (по всем репозиториям проекта).
pub fn changes(desk: &Desk, pid: &str) -> Vec<Change> {
    let Some(ctx) = super::project_ctx(&desk.config(), pid) else { return vec![] };
    let entry = super::tuning::entry(desk, pid).unwrap_or(Value::Null);
    let mut out = Vec::new();
    for (name, path) in &ctx.repos {
        let fp = conventions::fingerprint(Path::new(path));
        let sig = conventions::signature(&fp);
        let rev = &state(&entry)["reviewed"][name];
        if rev["sig"].as_str() == Some(sig.as_str()) {
            continue;
        }
        let old: BTreeMap<String, (String, usize)> = rev["files"]
            .as_object()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), (v["hash"].as_str().unwrap_or("").to_string(), v["lines"].as_u64().unwrap_or(0) as usize))).collect())
            .unwrap_or_default();
        let initial = rev.is_null();
        let mut lines = Vec::new();
        for (f, h, n) in &fp {
            match old.get(f) {
                _ if initial => lines.push(format!("{f} — {n} строк")),
                None => lines.push(format!("{f} — новый, {n} строк")),
                Some((oh, on)) if oh != h => lines.push(format!("{f} — изменён, строк {on} → {n}")),
                _ => {}
            }
        }
        for f in old.keys().filter(|f| !fp.iter().any(|x| &x.0 == *f)) {
            lines.push(format!("{f} — удалён"));
        }
        out.push(Change { repo: name.clone(), path: path.clone(), sig, files: fp, lines, initial });
    }
    out
}

fn files_json(files: &[(String, String, usize)]) -> Value {
    let m: Map<String, Value> = files.iter().map(|(f, h, n)| (f.clone(), json!({ "hash": h, "lines": n }))).collect();
    Value::Object(m)
}

/// Изменить `rulesState` проекта. Нет записи проекта в хранилище — ошибка (некуда писать).
fn update_state(desk: &Desk, pid: &str, f: impl FnOnce(&mut Map<String, Value>)) -> Result<(), String> {
    super::permit_library::update_store(&desk.paths.data_dir, |s| {
        let p = s["projects"].as_array_mut().and_then(|a| a.iter_mut().find(|p| p["id"].as_str() == Some(pid))).ok_or("Нет записи проекта в projects.json")?;
        if !p[STATE_KEY].is_object() {
            p[STATE_KEY] = json!({});
        }
        f(p[STATE_KEY].as_object_mut().unwrap());
        Ok(())
    })
    .map(|_| ())
}

fn obj<'a>(m: &'a mut Map<String, Value>, k: &str) -> &'a mut Map<String, Value> {
    if !m.get(k).is_some_and(Value::is_object) {
        m.insert(k.into(), json!({}));
    }
    m.get_mut(k).unwrap().as_object_mut().unwrap()
}

/// Запись в журнал `rules` проекта.
pub fn log(desk: &Desk, pid: &str, text: &str) {
    tracing::info!("правила {pid}: {text}");
    let _ = update_state(desk, pid, |s| {
        let l = s.entry("log").or_insert_with(|| json!([]));
        if let Some(a) = l.as_array_mut() {
            a.push(json!({ "at": store::now(), "kind": "rules", "text": store::clip(text, 600) }));
            let n = a.len();
            if n > LOG_KEEP {
                a.drain(..n - LOG_KEEP);
            }
        }
    });
}

fn mark_reviewed(desk: &Desk, pid: &str, c: &Change, by: &str) {
    let _ = update_state(desk, pid, |s| {
        obj(s, "reviewed").insert(c.repo.clone(), json!({ "sig": c.sig, "files": files_json(&c.files), "at": store::now(), "by": by }));
        obj(s, "pending").remove(&c.repo);
    });
}

/// Куратор не может читать сейчас: на паузе, встал или упёрся в суточные пределы.
pub fn curator_busy(desk: &Desk, pid: &str) -> Option<String> {
    let m = desk.board.memory.get(pid, &Agent::Curator);
    if m.auto.paused {
        return Some("куратор на паузе".into());
    }
    if let Some(r) = &m.auto.stopped {
        return Some(format!("куратор встал: {r}"));
    }
    let cfg = &desk.config().board.auto;
    if m.auto.day == chrono::Local::now().format("%Y-%m-%d").to_string() {
        if m.auto.day_turns >= cfg.daily_turns {
            return Some(format!("суточный предел {} ходов", cfg.daily_turns));
        }
        if cfg.daily_tokens > 0 && m.auto.day_tokens >= cfg.daily_tokens {
            return Some(format!("суточный предел {} токенов", cfg.daily_tokens));
        }
    }
    None
}

fn note_text(list: &[&Change]) -> String {
    let mut s = String::from("[доска] правила репозитория ");
    s.push_str(&list.iter().map(|c| c.repo.as_str()).collect::<Vec<_>>().join(", "));
    s.push_str(if list.iter().all(|c| c.initial) { " ещё не просмотрены:\n" } else { " изменились:\n" });
    for c in list {
        s.push_str(&format!("\n{} ({}){}:\n", c.repo, c.path, if c.initial { " — первое знакомство" } else { "" }));
        for l in c.lines.iter().take(25) {
            s.push_str(&format!("- {l}\n"));
        }
    }
    s.push_str(&format!(
        "\nПрочитай эти файлы и реши, когда агентам задач какой скилл и какое правило применять (коммиты, ветки, PR/MR, проверки). \
Затем вызови `{TOOL}` по каждому репозиторию: repo, rules (формат коммитов и т. п., если есть) и skills — какой скилл важный, \
на каких фазах, по каким словам задачи, для багов ли, и when — когда его применять. Пустой вызов (только repo) — «просмотрено, менять нечего». \
Заданное владельцем вручную не перезаписывается."
    ));
    s
}

fn pending_sig(entry: &Value, repo: &str) -> Option<String> {
    state(entry)["pending"][repo]["sig"].as_str().map(String::from)
}

/// Проверка правил проекта: изменения — куратору (или дешёвой модели) одной заметкой, один раз.
pub async fn check(desk: &Arc<Desk>, pid: &str, why: &str) {
    if !super::native(&desk.config(), pid) {
        return;
    }
    let _g = desk.board.lock_for(&format!("{pid}#rules-review")).await;
    let Some(entry) = super::tuning::entry(desk, pid) else { return };
    let all = changes(desk, pid);
    // Репозиторий без файлов правил — смотреть нечего: отмечен сразу, без заметки.
    let mut todo: Vec<&Change> = Vec::new();
    for c in &all {
        if c.files.is_empty() {
            mark_reviewed(desk, pid, c, desk.config().lang.tr("панель (файлов правил нет)", "panel (no rule files)"));
        } else if pending_sig(&entry, &c.repo).as_deref() != Some(c.sig.as_str()) {
            todo.push(c);
        }
    }
    if todo.is_empty() {
        return;
    }
    let names = todo.iter().map(|c| c.repo.as_str()).collect::<Vec<_>>().join(", ");
    let model = entry[REVIEW_KEY]["model"].as_str().map(str::trim).filter(|m| !m.is_empty()).map(String::from);
    if let Some(m) = model {
        for c in &todo {
            match cheap_review(desk, pid, c, &m).await {
                Ok(()) => log(desk, pid, &format!("{}: правила прочитала модель {m} ({why})", c.repo)),
                Err(e) => log(desk, pid, &format!("{}: модель {m} не справилась ({e:#}) — отложено ({why})", c.repo)),
            }
        }
        return;
    }
    if let Some(busy) = curator_busy(desk, pid) {
        log(desk, pid, &format!("{names}: правила изменились — отложено, {busy} ({why})"));
        return;
    }
    let text = note_text(&todo);
    let _ = update_state(desk, pid, |s| {
        let p = obj(s, "pending");
        for c in &todo {
            p.insert(c.repo.clone(), json!({ "sig": c.sig, "at": store::now() }));
        }
    });
    log(desk, pid, &format!("{names}: заметка куратору ({why})"));
    super::session::post_curator(desk, pid, &text, true).await;
}

/// «Проверить заново»: снять отметку о проверке репозитория.
pub fn request_again(desk: &Desk, pid: &str, repo: &str) -> Result<(), String> {
    let ctx = super::project_ctx(&desk.config(), pid).ok_or("У проекта нет доски")?;
    if ctx.repo(repo).is_none() {
        return Err(format!("Нет репозитория {repo}"));
    }
    update_state(desk, pid, |s| {
        obj(s, "reviewed").remove(repo);
        obj(s, "pending").remove(repo);
    })
}

/// Проверять по таймеру все проекты своей доски.
pub async fn run_loop(desk: Arc<Desk>) {
    loop {
        for pid in desk.config().project_ids() {
            if super::native(&desk.config(), &pid) {
                check(&desk, &pid, "таймер").await;
            }
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// Проверить в фоне (запуск сессии, слияние).
pub fn spawn_check(desk: &Arc<Desk>, pid: &str, why: &'static str) {
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::spawn(async move { check(&d, &p, why).await });
}

// ---------- запись правил куратором ----------

/// Поля скилла, которые куратор может задать.
const SKILL_KEYS: [&str; 6] = ["essential", "phases", "keywords", "bugOnly", "checklist", "when"];

/// Применить решение по репозиторию (`set_repo_rules` или дешёвая модель). Заданное владельцем не
/// трогается: правила и скиллы куратора лежат своим слоем, владелец выше. Ответ — что занято владельцем.
pub fn apply(desk: &Desk, pid: &str, a: &Value, by: &str) -> anyhow::Result<Value> {
    let ctx = super::project_ctx(&desk.config(), pid).ok_or_else(|| anyhow!("У проекта нет доски"))?;
    let repo = a["repo"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("Нужен repo"))?;
    let (name, path) = ctx.repo(repo).cloned().ok_or_else(|| anyhow!("Нет репозитория {repo}; есть: {}", ctx.repos.iter().map(|r| r.0.as_str()).collect::<Vec<_>>().join(", ")))?;
    let entry = super::tuning::entry(desk, pid).unwrap_or(Value::Null);
    let owner_rules = &entry[conventions::LIVE_KEY]["repos"][&name];
    let owner_skills = &entry[super::skill_inject::SETTINGS_KEY];
    let mut held: Vec<String> = Vec::new();
    let mut rules = Map::new();
    if let Some(r) = a["rules"].as_object() {
        for k in FIELDS {
            if let Some(v) = r.get(k).filter(|v| !v.is_null()) {
                if !owner_rules[k].is_null() {
                    held.push(format!("rules.{k}"));
                }
                rules.insert(k.into(), v.clone());
            }
        }
        if let Some(p) = rules.get("commitPattern").and_then(Value::as_str) {
            regex::Regex::new(p).map_err(|e| anyhow!("commitPattern — не регулярное выражение: {e}"))?;
        }
    }
    let mut skills = Map::new();
    for s in a["skills"].as_array().into_iter().flatten() {
        let Some(sname) = s["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else { continue };
        let mut e = Map::new();
        for k in SKILL_KEYS {
            if let Some(v) = s.get(k).filter(|v| !v.is_null()) {
                if !owner_skills[sname][k].is_null() || (k == "phases" && owner_skills[sname]["phases"].is_array()) {
                    held.push(format!("skills.{sname}.{k}"));
                }
                e.insert(k.into(), v.clone());
            }
        }
        e.insert("by".into(), json!(by));
        skills.insert(sname.to_string(), Value::Object(e));
    }
    let fp = conventions::fingerprint(Path::new(&path));
    let change = Change { repo: name.clone(), path: path.clone(), sig: conventions::signature(&fp), files: fp, lines: vec![], initial: false };
    let n_rules = rules.len();
    let n_skills = skills.len();
    update_state(desk, pid, |s| {
        if a.get("rules").is_some() {
            let mut r = rules;
            if !r.is_empty() {
                r.insert("_source".into(), json!(by));
            }
            obj(s, "curator").insert(name.clone(), Value::Object(r));
        }
        if a.get("skills").is_some() {
            obj(s, "curatorSkills").insert(name.clone(), Value::Object(skills));
        }
    })
    .map_err(|e| anyhow!(e))?;
    mark_reviewed(desk, pid, &change, by);
    log(desk, pid, &format!("{name}: {by} задал правил {n_rules}, скиллов {n_skills}{}", if held.is_empty() { String::new() } else { format!("; у владельца (не меняется): {}", held.join(", ")) }));
    Ok(json!({ "ok": true, "repo": name, "rules": n_rules, "skills": n_skills, "ownerHeld": held, "note": if held.is_empty() { "" } else { "эти поля владелец задал вручную — действует его значение" } }))
}

pub fn curator_tools() -> Vec<Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    vec![json!({
        "name": TOOL,
        "description": "Record repository rules after reading its rule files (note «правила репозитория … изменились»): commit/branch/PR format and when agents apply which skill. The owner's manual settings win; repo alone = nothing to change.",
        "inputSchema": { "type": "object", "required": ["repo"], "properties": {
            "repo": s("project repository name"),
            "rules": { "type": "object", "description": "fields (all optional): commitPattern (regex of the first line), commitExample, commitStyle (conventional | issue | issue-bracket | jira), commitTypes [], language (ru | en), subjectMax, trailers [], mergeTemplate, syncTemplate, branchTemplate, prTitleTemplate, prBodyTemplate (placeholders {task.title} {task.id} {task.number} {redmine} {type} {slug} {base}), notes [] — short rules for the agent" },
            "skills": { "type": "array", "description": "per repository and harness skill", "items": { "type": "object", "required": ["name"], "properties": {
                "name": s("skill name"), "essential": { "type": "boolean", "description": "insert its checklist into the phase message" },
                "phases": { "type": "array", "items": { "type": "string" }, "description": "planning | running | review" },
                "keywords": { "type": "array", "items": { "type": "string" }, "description": "words in the task that make it needed (empty — always)" },
                "bugOnly": { "type": "boolean" }, "checklist": s("a short checklist instead of a SKILL.md digest"), "when": s("when to apply — one phrase, goes to the agent")
            } } }
        } }
    })]
}

pub async fn tool_call(desk: &Arc<Desk>, caller: &Caller, name: &str, a: &Value) -> Option<anyhow::Result<Value>> {
    (caller.role == Role::Curator && name == TOOL).then(|| apply(desk, &caller.project, a, conventions::ORIGIN_CURATOR))
}

// ---------- дешёвая модель ----------

fn review_prompt(c: &Change) -> String {
    let mut s = format!("Репозиторий {} ({}). Файлы правил:\n", c.repo, c.path);
    for (f, _, _) in &c.files {
        let text = std::fs::read_to_string(Path::new(&c.path).join(f)).unwrap_or_default();
        s.push_str(&format!("\n=== {f} ===\n{}\n", store::clip(&text, FILE_CHARS)));
    }
    s
}

/// Системный промпт дешёвого разбора правил (без строки о языке заметок — она по `ui.lang`).
const RULES_SYSTEM: &str = "You read a git repository's rules for coding agents. Reply with ONLY JSON: {\"rules\": {commitPattern?, commitExample?, commitStyle? (conventional|issue|issue-bracket|jira), language? (ru|en), subjectMax?, trailers?, branchTemplate?, prTitleTemplate?, notes? []}, \"skills\": [{\"name\", \"essential\", \"phases\": [planning|running|review], \"keywords\": [], \"bugOnly\", \"when\"}]}. Template placeholders: {task.title} {redmine} {type} {slug}. Only what the files say explicitly.";

async fn cheap_review(desk: &Desk, pid: &str, c: &Change, model: &str) -> anyhow::Result<()> {
    let target = crate::cliproxy::cliproxy_target(&*desk.env)?;
    let body = json!({
        "model": model,
        "max_tokens": 1500,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": format!("{} Write notes and when in {}.", RULES_SYSTEM, desk.config().lang.tr("Russian", "English")) },
            { "role": "user", "content": review_prompt(c) },
        ],
    });
    let text = crate::model_router::spend_as(pid, "service/rules", crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body, Duration::from_secs(60))).await?;
    let v = parse_json(&text).ok_or_else(|| anyhow!("ответ не JSON"))?;
    let mut a = json!({ "repo": c.repo });
    if v["rules"].is_object() {
        a["rules"] = v["rules"].clone();
    }
    if v["skills"].is_array() {
        a["skills"] = v["skills"].clone();
    }
    apply(desk, pid, &a, &format!("модель {model}")).map(|_| ())
}

/// JSON из ответа модели (с ```json и текстом вокруг).
pub fn parse_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    serde_json::from_str(&text[start..=end]).ok()
}
