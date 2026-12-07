//! «Важные» скиллы: панель сама вставляет короткий чек-лист скилла в сообщение фазы.
//!
//! Скилл срабатывает, только когда модель сама решит вызвать его по описанию, а модели не от
//! Anthropic (GPT, Gemini, Grok через CLIProxy, BotHub, Cursor) делают это редко. Поэтому у скилла
//! можно включить флаг «важный»: панель вставит его сжатый чек-лист в сообщение фазы в нужный момент
//! — `verify` на Review, шаги `bug-fix` на Planning/Running задач-багов, остальные — по своему
//! триггеру (фазы и ключевые слова). Только в сообщение фазы, системный промпт не меняется (кэш).
//!
//! Скиллы — `.claude/skills/*/SKILL.md` репозиториев проекта и харнеса (`desk.config.harness_path`).
//! Ключи записи проекта (действуют на лету):
//! - `injectEssentialSkills`: `"all"` (всем моделям), `"nonClaude"` (по умолчанию: только не Claude), `"off"`;
//! - `skillSettings: { "<скилл>": { "essential": bool, "checklist": "текст", "phases": ["review"], "keywords": ["…"], "bugOnly": bool } }`
//!   — не заданное берётся по умолчанию: `verify` и `bug-fix` важные со своим триггером, остальные — нет.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use axum::extract::{Path as AxPath, State};
use axum::response::{IntoResponse, Response as HttpResponse};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::Desk;

use super::store::Task;

/// Режим вставки (`all` / `nonClaude` / `off`).
pub const MODE_KEY: &str = "injectEssentialSkills";
/// Настройки скиллов по имени.
pub const SETTINGS_KEY: &str = "skillSettings";
/// Оба ключа действуют на лету (для `project_store::without_live`).
pub const LIVE_KEYS: [&str; 2] = [MODE_KEY, SETTINGS_KEY];
/// Фазы, в которые панель шлёт сообщения агенту задачи.
pub const PHASES: [&str; 3] = ["planning", "running", "review"];
/// Чек-лист по умолчанию: не больше стольких пунктов и символов.
const CHECK_ITEMS: usize = 8;
const CHECK_CHARS: usize = 1200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    All,
    NonClaude,
    Off,
}

impl Mode {
    pub fn parse(v: &Value) -> Mode {
        match v.as_str().map(str::trim) {
            Some("all") => Mode::All,
            Some("off") => Mode::Off,
            _ => Mode::NonClaude,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::All => "all",
            Mode::NonClaude => "nonClaude",
            Mode::Off => "off",
        }
    }
    /// Вставлять ли для этой модели сессии.
    pub fn applies(self, model: Option<&str>) -> bool {
        match self {
            Mode::All => true,
            Mode::Off => false,
            Mode::NonClaude => !is_claude(model),
        }
    }
}

/// Модель — Claude (в том числе через маршрут `bothub/claude-…`). Без модели — Claude Code по умолчанию.
pub fn is_claude(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) else { return true };
    let lower = m.to_ascii_lowercase();
    if matches!(lower.as_str(), "default" | "auto" | "inherit") || lower.contains("fable") {
        return true;
    }
    crate::models::family_of(m) == "claude"
}

/// Скилл на диске.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
    /// `repo` — репозиторий проекта, `harness` — общий харнес.
    pub source: String,
    pub path: String,
    #[serde(skip)]
    pub body: String,
    /// Репозиторий проекта, где лежит скилл (`None` — харнес или общая папка проекта).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

/// Когда вставлять: фазы, ключевые слова в названии и описании задачи, только у задач-багов.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    pub phases: Vec<String>,
    pub keywords: Vec<String>,
    pub bug_only: bool,
}

impl Trigger {
    pub fn is_empty(&self) -> bool {
        self.phases.is_empty()
    }
    pub fn matches(&self, phase: &str, task: &Task) -> bool {
        if !self.phases.iter().any(|p| p == phase) || (self.bug_only && !is_bug_task(task)) {
            return false;
        }
        if self.keywords.is_empty() {
            return true;
        }
        let text = format!("{}\n{}", task.title, task.description).to_lowercase();
        self.keywords.iter().map(|k| k.trim().to_lowercase()).any(|k| !k.is_empty() && text.contains(&k))
    }
}

/// Действующая настройка скилла (заданное владельцем поверх умолчаний).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillConf {
    pub essential: bool,
    pub essential_default: bool,
    pub checklist: String,
    pub checklist_default: String,
    pub checklist_custom: bool,
    pub trigger: Trigger,
    pub trigger_default: Trigger,
    pub trigger_custom: bool,
    /// Когда применять (от куратора, `rules_review.rs`) — уходит агенту с чек-листом.
    pub when: String,
    /// Откуда «важный»: `владелец`, `куратор` или `по умолчанию`.
    pub origin: String,
    /// Скилл о коммитах, ветках или PR: важный по умолчанию и для всех моделей (политика проекта).
    pub rules_skill: bool,
}

/// Скилл о коммитах, ветках или PR/MR (по имени или описанию): правило проекта, не подсказка модели.
pub fn is_rules_skill(meta: &SkillMeta) -> bool {
    let name = meta.name.to_lowercase();
    let desc = meta.description.to_lowercase();
    let words = ["commit", "коммит", "pull request", "pull-request", "merge request", "merge-request", "пул-реквест", "ветк", "branch name", "branch naming", "имя ветки", "имена веток"];
    ["commit", "коммит", "branch", "ветк"].iter().any(|w| name.contains(w))
        || name.split(['-', '_']).any(|p| p == "pr" || p == "mr")
        || words.iter().any(|w| desc.contains(w))
        || (desc.contains(" pr ") || desc.contains(" pr,") || desc.contains(" mr ")) && (desc.contains("title") || desc.contains("заголов"))
}

/// Умолчания встроенных скиллов: (важный, триггер). Скиллы о коммитах, ветках и PR — важные на Running и Review.
fn builtin(meta: &SkillMeta) -> (bool, Trigger) {
    let ph = |p: &[&str]| p.iter().map(|s| s.to_string()).collect();
    match meta.name.as_str() {
        "verify" => (true, Trigger { phases: ph(&["review"]), keywords: vec![], bug_only: false }),
        "bug-fix" | "bugfix" | "fix-bug" => (true, Trigger { phases: ph(&["planning", "running"]), keywords: vec![], bug_only: true }),
        _ if is_rules_skill(meta) => (true, Trigger { phases: ph(&["running", "review"]), keywords: vec![], bug_only: false }),
        _ => (false, Trigger::default()),
    }
}

/// Слой куратора для скилла в репозитории `repo` (`rulesState.curatorSkills`).
fn curator_layer<'a>(entry: &'a Value, repo: Option<&str>, name: &str) -> &'a Value {
    let all = &entry[super::conventions::STATE_KEY]["curatorSkills"];
    match repo.map(|r| &all[r][name]).filter(|v| v.is_object()) {
        Some(v) => v,
        None => &all["*"][name],
    }
}

fn strings(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
}

/// Настройка скилла из записи проекта.
pub fn conf(meta: &SkillMeta, entry: &Value) -> SkillConf {
    conf_in(meta, entry, meta.repo.as_deref())
}

/// Настройка скилла для задач репозитория `repo`: владелец (`skillSettings`) → куратор → умолчания.
pub fn conf_in(meta: &SkillMeta, entry: &Value, repo: Option<&str>) -> SkillConf {
    let (b_ess, b_trig) = builtin(meta);
    let cur = curator_layer(entry, repo, &meta.name);
    let ess_def = cur["essential"].as_bool().unwrap_or(b_ess);
    let trig_def = if cur.get("phases").is_some_and(Value::is_array) {
        Trigger {
            phases: strings(&cur["phases"]).unwrap_or_default().into_iter().filter(|p| PHASES.contains(&p.as_str())).collect(),
            keywords: strings(&cur["keywords"]).unwrap_or_default(),
            bug_only: cur["bugOnly"].as_bool().unwrap_or(false),
        }
    } else {
        b_trig
    };
    let s = &entry[SETTINGS_KEY][&meta.name];
    let checklist_default = cur["checklist"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(|| condense(&meta.body));
    let custom = s["checklist"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let trigger_custom = s.get("phases").is_some_and(Value::is_array);
    let trigger = if trigger_custom {
        Trigger {
            phases: strings(&s["phases"]).unwrap_or_default().into_iter().filter(|p| PHASES.contains(&p.as_str())).collect(),
            keywords: strings(&s["keywords"]).unwrap_or_default(),
            bug_only: s["bugOnly"].as_bool().unwrap_or(false),
        }
    } else {
        trig_def.clone()
    };
    SkillConf {
        essential: s["essential"].as_bool().unwrap_or(ess_def),
        essential_default: ess_def,
        checklist: custom.clone().unwrap_or_else(|| checklist_default.clone()),
        checklist_default,
        checklist_custom: custom.is_some(),
        trigger,
        trigger_default: trig_def,
        trigger_custom,
        when: cur["when"].as_str().map(str::trim).unwrap_or("").to_string(),
        origin: if s.get("essential").is_some_and(Value::is_boolean) {
            "владелец".into()
        } else if cur.get("essential").is_some_and(Value::is_boolean) {
            "куратор".into()
        } else {
            "по умолчанию".into()
        },
        rules_skill: is_rules_skill(meta),
    }
}

/// Запись настройки скилла для `skillSettings` (только отличия от умолчаний; `None` — всё по умолчанию).
pub fn conf_json(c: &SkillConf) -> Option<Value> {
    let mut m = serde_json::Map::new();
    if c.essential != c.essential_default {
        m.insert("essential".into(), json!(c.essential));
    }
    if c.checklist_custom {
        m.insert("checklist".into(), json!(c.checklist));
    }
    if c.trigger_custom {
        m.insert("phases".into(), json!(c.trigger.phases));
        m.insert("keywords".into(), json!(c.trigger.keywords));
        m.insert("bugOnly".into(), json!(c.trigger.bug_only));
    }
    (!m.is_empty()).then_some(Value::Object(m))
}

// ---------- SKILL.md ----------

/// (имя, описание, тело без frontmatter). Описание может быть многострочным (`>-`).
pub fn parse_skill(text: &str) -> (Option<String>, String, String) {
    let Some(rest) = text.strip_prefix("---") else { return (None, String::new(), text.to_string()) };
    let Some(end) = rest.find("\n---") else { return (None, String::new(), text.to_string()) };
    let head = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['-', '\n', '\r']).to_string();
    let (mut name, mut desc) = (None, String::new());
    let mut in_desc = false;
    for line in head.lines() {
        if in_desc && (line.starts_with(' ') || line.starts_with('\t')) {
            desc = format!("{desc} {}", line.trim()).trim().to_string();
            continue;
        }
        in_desc = false;
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k.trim() {
            "name" => name = Some(v.trim_matches(['"', '\'']).to_string()),
            "description" => {
                if matches!(v, ">" | ">-" | "|" | "|-" | "") {
                    in_desc = true;
                } else {
                    desc = v.trim_matches(['"', '\'']).to_string();
                }
            }
            _ => {}
        }
    }
    (name.filter(|n| !n.is_empty()), desc, body)
}

fn clean(line: &str) -> String {
    line.replace("**", "").replace('`', "").trim().to_string()
}

/// Сжатый чек-лист из тела SKILL.md: пункты списков, не больше двух на раздел (с заголовком раздела),
/// всего до [`CHECK_ITEMS`] пунктов. Без списков — первый абзац.
pub fn condense(body: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut section = String::new();
    let mut in_section = 0;
    let mut in_code = false;
    for raw in body.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        if let Some(h) = line.strip_prefix("## ").or_else(|| line.strip_prefix("### ")) {
            section = clean(h.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' '));
            in_section = 0;
            continue;
        }
        // Только пункты верхнего уровня.
        if raw.starts_with(' ') || raw.starts_with('\t') {
            continue;
        }
        let item = if let Some(x) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(x)
        } else {
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            (digits > 0 && line[digits..].starts_with(". ")).then(|| &line[digits + 2..])
        };
        let Some(item) = item else { continue };
        if (!section.is_empty() && in_section >= 2) || out.len() >= CHECK_ITEMS {
            continue;
        }
        in_section += 1;
        let mut t = clean(item);
        if t.chars().count() > 200 {
            t = format!("{}…", t.chars().take(200).collect::<String>());
        }
        out.push(if section.is_empty() { format!("- {t}") } else { format!("- {section}: {t}") });
    }
    if out.is_empty() {
        let para = body.split("\n\n").map(str::trim).find(|p| !p.is_empty() && !p.starts_with('#')).unwrap_or("");
        return clean(para).chars().take(CHECK_CHARS).collect();
    }
    let mut s = out.join("\n");
    if s.chars().count() > CHECK_CHARS {
        s = s.chars().take(CHECK_CHARS).collect();
    }
    s
}

/// Скиллы папки `<dir>/.claude/skills/*/SKILL.md`.
pub fn skills_in(dir: &Path, source: &str) -> Vec<SkillMeta> {
    let root = dir.join(".claude").join("skills");
    let Ok(rd) = std::fs::read_dir(&root) else { return vec![] };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(p.join("SKILL.md")).ok()?;
            let (name, description, body) = parse_skill(&text);
            let dir_name = p.file_name()?.to_string_lossy().into_owned();
            Some(SkillMeta { name: name.unwrap_or(dir_name), description, source: source.into(), path: p.join("SKILL.md").to_string_lossy().into_owned(), body, repo: None })
        })
        .collect()
}

/// Скиллы проекта: репозитории проекта, затем харнес; одноимённые — первый (репозиторий важнее).
pub fn discover(desk: &Desk, pid: &str) -> Vec<SkillMeta> {
    let mut dirs: Vec<(PathBuf, &str)> = crate::project_skills::repos(desk, pid).unwrap_or_default().into_iter().map(|p| (p, "repo")).collect();
    if let Some(h) = &desk.config().harness_path {
        dirs.push((PathBuf::from(h), "harness"));
    }
    let ctx = super::project_ctx(&desk.config(), pid);
    let mut out: Vec<SkillMeta> = Vec::new();
    for (d, src) in dirs {
        let repo = ctx.as_ref().and_then(|c| c.repos.iter().find(|(_, p)| Path::new(p) == d).map(|(n, _)| n.clone()));
        for mut s in skills_in(&d, src) {
            s.repo = repo.clone();
            // Одноимённые: один на репозиторий (у задачи — скилл её репозитория); харнес — если нет своего.
            if !out.iter().any(|o| o.name == s.name && (o.repo == s.repo || s.repo.is_none())) {
                out.push(s);
            }
        }
    }
    out
}

// ---------- задачи-баги ----------

const BUG_WORDS: &[&str] = &["баг", "bug", "ошибк", "исправ", "fix", "crash", "краш", "падает", "падени", "вылет", "сломал", "regression", "регресс", "дефект", "defect", "hotfix"];
const BUG_TRACKERS: &[&str] = &["ошибка", "bug", "баг", "дефект", "defect"];

/// Текст похож на баг: слово начинается с одного из [`BUG_WORDS`] или «не работает».
pub fn is_bug_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("не работает") || lower.split(|c: char| !c.is_alphanumeric()).any(|w| !w.is_empty() && BUG_WORDS.iter().any(|b| w.starts_with(b)))
}

/// Задача — баг: по названию, меткам (`labels:` / `метки:` / `[bug]`) или трекеру Redmine
/// (вторая строка описания задачи из Redmine: «Ошибка, статус …»).
pub fn is_bug_task(t: &Task) -> bool {
    if is_bug_text(&t.title) {
        return true;
    }
    let mut lines = t.description.lines().map(str::trim);
    while let Some(l) = lines.next() {
        let lower = l.to_lowercase();
        if lower.starts_with("задача redmine #") {
            if let Some(meta) = lines.next() {
                let tracker = meta.split(',').next().unwrap_or("").trim().to_lowercase();
                if BUG_TRACKERS.contains(&tracker.as_str()) {
                    return true;
                }
            }
            continue;
        }
        if (lower.starts_with("labels:") || lower.starts_with("метки:")) && is_bug_text(l.split_once(':').map(|x| x.1).unwrap_or("")) {
            return true;
        }
    }
    false
}

// ---------- вставка в сообщение фазы ----------

/// Абзац с чек-листами важных скиллов для фазы, если режим велит вставлять для этой модели.
pub fn build_note(skills: &[SkillMeta], entry: &Value, phase: &str, task: &Task, model: Option<&str>) -> Option<String> {
    let mode = Mode::parse(&entry[MODE_KEY]);
    if mode == Mode::Off {
        return None;
    }
    let repo = task.repo_name.as_deref();
    let blocks: Vec<String> = skills
        .iter()
        // Скиллы репозитория задачи, общие и харнеса; других репозиториев проекта — нет.
        .filter(|s| s.repo.is_none() || repo.is_none() || s.repo.as_deref() == repo)
        // Харнес с тем же именем, что у скилла репозитория, — не нужен.
        .filter(|s| s.repo.is_some() || !skills.iter().any(|o| o.name == s.name && o.repo.is_some() && (repo.is_none() || o.repo.as_deref() == repo)))
        .filter_map(|s| {
            let c = conf_in(s, entry, repo.or(s.repo.as_deref()));
            // Скилл о коммитах, ветках, PR — политика проекта: всем моделям.
            let applies = c.rules_skill || mode.applies(model);
            let when = if c.when.is_empty() { String::new() } else { format!("When: {}\n", c.when) };
            (applies && c.essential && !c.checklist.trim().is_empty() && c.trigger.matches(phase, task))
                .then(|| format!("Skill «{}» — do these steps in this phase (full text: {}):\n{when}{}", s.name, s.path, c.checklist.trim()))
        })
        .collect();
    (!blocks.is_empty()).then(|| format!("Required project steps (the panel reminds you of them; no need to invoke the skill separately).\n\n{}", blocks.join("\n\n")))
}

/// Для `engine::launch_phase`: модель — у живой сессии задачи (после смены модели фазы).
pub fn phase_note(desk: &Desk, pid: &str, task_id: &str, phase: &str, sid: &str) -> Option<String> {
    let entry = super::tuning::entry(desk, pid).unwrap_or(Value::Null);
    if Mode::parse(&entry[MODE_KEY]) == Mode::Off {
        return None;
    }
    let mut t = desk.board.task(pid, task_id).ok()?;
    // Репозиторий задачи по имени (у задачи без своего — по умолчанию у проекта).
    if t.repo_name.is_none() {
        if let Some(ctx) = super::project_ctx(&desk.config(), pid) {
            t.repo_name = super::conventions::task_repo(&ctx, &t).map(|r| r.0);
        }
    }
    let model = desk.claude().session(sid).and_then(|s| s.model).or_else(|| t.failover_model.clone()).or_else(|| t.launched_model.clone());
    let skills = discover(desk, pid);
    let note = build_note(&skills, &entry, phase, &t, model.as_deref())?;
    let names: Vec<&str> = skills.iter().filter(|s| note.contains(&format!("«{}»", s.name))).map(|s| s.name.as_str()).collect();
    desk.board.log(pid, task_id, "skills", &format!("{phase}: чек-лист {}", names.join(", ")));
    Some(note)
}

// ---------- API ----------

/// `GET /api/p/:pid/board/skills` — скиллы с настройками и вызовами по моделям за 30 дней.
async fn route_get(State(desk): State<AppState>, AxPath(pid): AxPath<String>) -> Result<HttpResponse, ApiError> {
    if !super::native(&desk.config(), &pid) {
        return Err(ApiError::new(404, "У проекта нет своей доски"));
    }
    let entry = super::tuning::entry(&desk, &pid).unwrap_or(Value::Null);
    let skills = discover(&desk, &pid);
    let sessions = super::skill_usage::project_sessions(&desk, &pid);
    let names: Vec<String> = skills.iter().map(|s| s.name.clone()).collect();
    let usage = tokio::task::spawn_blocking(move || super::skill_usage::per_skill(&sessions, &super::skill_usage::since_iso(30), &names))
        .await
        .map_err(|e| ApiError::new(500, format!("{e}")))?;
    let list: Vec<Value> = skills
        .iter()
        .map(|s| {
            let mut v = serde_json::to_value(s).unwrap_or_default();
            v["conf"] = serde_json::to_value(conf(s, &entry)).unwrap_or_default();
            v["usage"] = json!(usage.get(&s.name).cloned().unwrap_or_default());
            v
        })
        .collect();
    Ok(Json(json!({ "mode": Mode::parse(&entry[MODE_KEY]).as_str(), "modeSet": entry.get(MODE_KEY).is_some(), "skills": list, "phases": PHASES })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/board/skills", get(route_get)).merge(super::skill_usage::routes())
}

/// Для тестов и сводок: настройки всех скиллов в виде `skillSettings`.
pub fn settings_json(skills: &[SkillMeta], entry: &Value) -> Value {
    let m: HashMap<String, Value> = skills.iter().filter_map(|s| conf_json(&conf(s, entry)).map(|v| (s.name.clone(), v))).collect();
    json!(m)
}

#[cfg(test)]
#[path = "skills_tests.rs"]
mod tests;
