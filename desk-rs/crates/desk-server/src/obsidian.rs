//! Заметки, проекты, «План работ», создание заметки, слежение за волтом — порт `obsidian.ts`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::bail;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_yaml::Value as Yaml;

use crate::config::{path_string, VaultLayout};
use crate::types::{PlanDoc, ProjectMeta, RedmineIssue, TaskNote, TaskNoteDetail};
use crate::util::encode_uri_component;

// ---------- frontmatter (как gray-matter) ----------

/// Делит файл на YAML-блок и тело, как `gray-matter` с разделителем `---`.
pub fn split_frontmatter(raw: &str) -> (Option<&str>, &str) {
    let Some(rest) = raw.strip_prefix("---") else { return (None, raw) };
    if rest.starts_with('-') {
        return (None, raw);
    }
    // Язык после «---» (```---yaml```) пропускаем до конца строки.
    let lang_end = rest.find('\n').map(|i| if rest[..i].trim().is_empty() { 0 } else { i }).unwrap_or(0);
    let rest = &rest[lang_end..];
    match rest.find("\n---") {
        None => (Some(rest), ""),
        Some(i) => {
            let mut content = &rest[i + 4..];
            content = content.strip_prefix('\r').unwrap_or(content);
            content = content.strip_prefix('\n').unwrap_or(content);
            (Some(&rest[..i]), content)
        }
    }
}

pub type Frontmatter = serde_yaml::Mapping;

/// Frontmatter и тело. Пустой блок — пустые данные; битый YAML — ошибка (как в TS).
pub fn parse_matter(raw: &str) -> anyhow::Result<(Frontmatter, String)> {
    let (block, content) = split_frontmatter(raw);
    let data = match block {
        None => Frontmatter::new(),
        Some(b) => {
            static COMMENT: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^\s*#[^\n]+").unwrap());
            if COMMENT.replace_all(b, "").trim().is_empty() {
                Frontmatter::new()
            } else {
                match serde_yaml::from_str::<Yaml>(b)? {
                    Yaml::Mapping(m) => m,
                    Yaml::Null => Frontmatter::new(),
                    _ => Frontmatter::new(),
                }
            }
        }
    };
    Ok((data, content.to_string()))
}

fn field<'a>(data: &'a Frontmatter, key: &str) -> Option<&'a Yaml> {
    data.get(Yaml::String(key.to_string()))
}

static TIMESTAMP: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\d{4}-\d{1,2}-\d{1,2}(?:[Tt ]\d{1,2}:\d{2}(?::\d{2}(?:\.\d*)?)?\s*(?:Z|[+-]\d{1,2}(?::?\d{2})?)?)?$").unwrap());

/// Даты YAML gray-matter превращает в Date; `str()` в TS отдаёт `YYYY-MM-DD` (UTC).
fn date_like(s: &str) -> Option<String> {
    if !TIMESTAMP.is_match(s) {
        return None;
    }
    if s.len() <= 10 {
        let d = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
        return Some(d.format("%Y-%m-%d").to_string());
    }
    let normalized = s.replace(' ', "T");
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(&normalized) {
        return Some(t.with_timezone(&chrono::Utc).format("%Y-%m-%d").to_string());
    }
    Some(s[..10].to_string())
}

fn js_string(v: &Yaml) -> Option<String> {
    match v {
        Yaml::Null => None,
        Yaml::Bool(b) => Some(b.to_string()),
        Yaml::Number(n) => Some(n.to_string()),
        Yaml::String(s) => Some(s.clone()),
        Yaml::Sequence(seq) => Some(seq.iter().map(|x| js_string(x).unwrap_or_default()).collect::<Vec<_>>().join(",")),
        Yaml::Mapping(_) => Some("[object Object]".into()),
        Yaml::Tagged(t) => js_string(&t.value),
    }
}

/// `str()` из obsidian.ts.
pub fn yaml_str(v: Option<&Yaml>) -> Option<String> {
    let v = v?;
    if let Yaml::String(s) = v {
        if s.is_empty() {
            return None;
        }
        if let Some(d) = date_like(s) {
            // Строка в кавычках осталась бы строкой; без кавычек — дата. serde_yaml их не различает,
            // но даты в заметках пишут без кавычек.
            return Some(d);
        }
    }
    js_string(v).filter(|s| !s.is_empty())
}

/// `Number(x) || null`.
pub fn yaml_num(v: Option<&Yaml>) -> Option<i64> {
    let n = match v? {
        Yaml::Number(n) => n.as_f64()?,
        Yaml::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            t.parse::<f64>().ok()?
        }
        Yaml::Bool(true) => 1.0,
        _ => return None,
    };
    if n.is_finite() && n != 0.0 && n.fract() == 0.0 {
        Some(n as i64)
    } else {
        None
    }
}

/// «[[client]]», «[[12350 Veo…|12350]]» → «client», «12350 Veo…».
pub fn strip_wikilink(value: &str) -> String {
    let v = value.strip_prefix("[[").unwrap_or(value);
    let v = v.strip_suffix("]]").unwrap_or(v);
    v.split('|').next().unwrap_or("").trim().to_string()
}

fn yaml_list(v: Option<&Yaml>) -> Vec<String> {
    if let Some(Yaml::Sequence(seq)) = v {
        return seq.iter().map(|x| strip_wikilink(&js_string(x).unwrap_or_default())).filter(|s| !s.is_empty()).collect();
    }
    match yaml_str(v) {
        Some(s) => s
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(strip_wikilink)
            .filter(|s| !s.is_empty())
            .collect(),
        None => vec![],
    }
}

struct Section {
    heading: String,
    body: String,
}

fn sections(body: &str) -> Vec<Section> {
    static H2: Lazy<Regex> = Lazy::new(|| Regex::new(r"^##\s+(.+)$").unwrap());
    let mut out: Vec<Section> = Vec::new();
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(c) = H2.captures(line) {
            out.push(Section { heading: c[1].trim().to_string(), body: String::new() });
        } else if let Some(cur) = out.last_mut() {
            cur.body.push_str(line);
            cur.body.push('\n');
        }
    }
    out
}

fn bullets(text: &str) -> Vec<String> {
    static B: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*[-*]\s+(.*)$").unwrap());
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter_map(|l| B.captures(l).map(|c| c[1].trim().to_string()))
        .filter(|l| !l.is_empty())
        .collect()
}

fn has_content(text: &str) -> bool {
    static EMPTY_BULLET: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^[ \t]*[-*][ \t]*\r?$").unwrap());
    !EMPTY_BULLET.replace_all(text, "").trim().is_empty()
}

static URL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"https?://[^\s)>\]]+").unwrap());
static MR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"/merge_requests/\d+|/pull/\d+").unwrap());

fn lower_starts(heading: &str, prefix: &str) -> bool {
    heading.to_lowercase().starts_with(&prefix.to_lowercase())
}

/// Разбор заметки задачи (чистая функция).
pub fn parse_task_note(vault_path: &str, vault_name: &str, rel_path: &str, raw: &str) -> anyhow::Result<TaskNoteDetail> {
    let (data, content) = parse_matter(raw)?;
    let secs = sections(&content);
    let find = |prefix: &'static str| secs.iter().filter(move |s| lower_starts(&s.heading, prefix));

    let mut mr_links: Vec<String> = Vec::new();
    for m in URL_RE.find_iter(&content) {
        let u = m.as_str().to_string();
        if MR_RE.is_match(&u) && !mr_links.contains(&u) {
            mr_links.push(u);
        }
    }
    static NONE_Q: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^(нет|—|-)\.?$").unwrap());
    let open_questions: Vec<String> =
        find("Открытые вопросы").flat_map(|s| bullets(&s.body)).filter(|q| !NONE_Q.is_match(q)).collect();
    static LEAD: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*[-*]\s+").unwrap());
    let mut warnings: Vec<String> = Vec::new();
    for l in content.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        if l.contains("⚠️") {
            let w = LEAD.replace(l, "").replace("**", "").trim().to_string();
            if !warnings.contains(&w) {
                warnings.push(w);
            }
        }
    }
    warnings.truncate(5);
    let has_analysis = ["Разбор", "План", "Что сделано"].iter().any(|p| find(p).any(|s| has_content(&s.body)));
    static H1: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^#\s+(.+)$").unwrap());
    let heading = H1.captures(&content).map(|c| c[1].trim().to_string());
    let file_title = Path::new(rel_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let file_title = file_title.strip_suffix(".md").unwrap_or(&file_title).to_string();
    static ID_PREFIX: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\d{4,6})\b").unwrap());
    static ID_STRIP: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\d{4,6}\s+").unwrap());
    let task_id = yaml_num(field(&data, "task_id"))
        .or_else(|| ID_PREFIX.captures(&file_title).and_then(|c| c[1].parse().ok()).filter(|n: &i64| *n != 0));
    let stripped = ID_STRIP.replace(&file_title, "").to_string();
    let title = if !stripped.is_empty() {
        stripped
    } else {
        heading.filter(|h| !h.is_empty()).unwrap_or(file_title.clone())
    };

    Ok(TaskNoteDetail {
        note: TaskNote {
            rel_path: rel_path.to_string(),
            abs_path: path_string(&Path::new(vault_path).join(rel_path)),
            title,
            task_id,
            issue: yaml_num(field(&data, "issue")),
            agtx_id: yaml_str(field(&data, "agtx")),
            board_id: yaml_str(field(&data, "board")),
            bug: yaml_num(field(&data, "bug")),
            kind: yaml_str(field(&data, "kind")),
            status: yaml_str(field(&data, "status")),
            projects: yaml_list(field(&data, "projects")),
            branches: yaml_list(field(&data, "branch")),
            updated: yaml_str(field(&data, "updated")),
            obsidian_url: obsidian_url(vault_name, rel_path),
            mr_links,
            open_questions,
            warnings,
            has_analysis,
        },
        body: content.trim().to_string(),
    })
}

pub fn obsidian_url(vault_name: &str, rel_path: &str) -> String {
    let file = rel_path.strip_suffix(".md").unwrap_or(rel_path);
    format!("obsidian://open?vault={}&file={}", encode_uri_component(vault_name), encode_uri_component(file))
}

/// Превью в одну строку: без **жирного**, `кода` и [[вики|ссылок]].
pub fn plain_text(md: &str) -> String {
    static WIKI: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\[([^\]|]+)(?:\|([^\]]+))?\]\]").unwrap());
    static LINK: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap());
    static MARK: Lazy<Regex> = Lazy::new(|| Regex::new(r"\*\*|__|`").unwrap());
    static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
    let s = WIKI.replace_all(md, |c: &regex::Captures| c.get(2).unwrap_or_else(|| c.get(1).unwrap()).as_str().to_string());
    let s = LINK.replace_all(&s, "$1");
    let s = MARK.replace_all(&s, "");
    WS.replace_all(&s, " ").trim().to_string()
}

pub fn safe_file_name(title: &str) -> String {
    static BAD: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[\\/:*?"<>|#^\[\]]"#).unwrap());
    static WS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
    let s = BAD.replace_all(title, " ");
    let s = WS.replace_all(&s, " ");
    let s: String = s.trim().chars().take(80).collect();
    s.trim().to_string()
}

fn kind_of(tracker: &str) -> String {
    let t = tracker.to_lowercase();
    if t.contains("ошибка") || t.contains("дефект") || t.contains("баг") {
        "дефект".into()
    } else if t.contains("фича") {
        "фича".into()
    } else {
        t
    }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn quote_yaml(value: &str) -> String {
    let simple = !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c));
    if simple {
        value.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_default()
    }
}

/// Вставляет строку в конец секции «## <heading>» (или в конец файла).
pub fn insert_into_section(content: &str, heading: &str, line: &str) -> String {
    let mut lines: Vec<String> = content.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    let target = format!("## {heading}");
    let Some(start) = lines.iter().position(|l| l.trim() == target) else {
        return format!("{}\n\n## {heading}\n{line}\n", content.trim_end());
    };
    let end = lines
        .iter()
        .enumerate()
        .position(|(i, l)| i > start && (l.starts_with("## ") || l.starts_with("##\t")))
        .unwrap_or(lines.len());
    let mut insert_at = end;
    while insert_at > start + 1 && lines[insert_at - 1].trim().is_empty() {
        insert_at -= 1;
    }
    lines.insert(insert_at, line.to_string());
    lines.join("\n")
}

/// Ссылки во frontmatter новой заметки рабочего проекта.
#[derive(Debug, Clone, Default)]
pub struct WorkNoteLinks {
    pub issue: Option<i64>,
    pub agtx: Option<String>,
    /// Задача своей доски (`board: <id>`); у неё `agtx` пуст.
    pub board: Option<String>,
    pub bug: Option<i64>,
    pub branch: Option<String>,
}

pub struct NewNote<'a> {
    pub issue: &'a RedmineIssue,
    pub description: String,
    pub title: String,
    pub projects: Vec<String>,
    pub branch: Option<String>,
    pub add_to_plan: bool,
}

/// Работа с волтом Obsidian.
pub struct Obsidian {
    pub vault_path: String,
    pub vault_name: String,
    pub layout: VaultLayout,
}

impl Obsidian {
    pub fn new(vault_path: &str, layout: &VaultLayout) -> Obsidian {
        let vault_name = Path::new(vault_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Obsidian { vault_path: vault_path.to_string(), vault_name, layout: layout.clone() }
    }

    pub fn exists(&self) -> bool {
        Path::new(&self.vault_path).exists()
    }

    fn abs(&self, rel: &str) -> PathBuf {
        Path::new(&self.vault_path).join(rel)
    }

    pub fn url(&self, rel: &str) -> String {
        obsidian_url(&self.vault_name, rel)
    }

    fn read_markdown_dir(&self, dir: &str) -> anyhow::Result<Vec<(String, String)>> {
        let abs = self.abs(dir);
        if !abs.exists() {
            return Ok(vec![]);
        }
        let mut files: Vec<String> = std::fs::read_dir(&abs)?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|f| f.ends_with(".md"))
            .collect();
        files.sort();
        files
            .into_iter()
            .map(|f| Ok((format!("{dir}/{f}"), std::fs::read_to_string(abs.join(&f))?)))
            .collect()
    }

    pub fn list_notes_in(&self, dir: &str) -> anyhow::Result<Vec<TaskNoteDetail>> {
        self.read_markdown_dir(dir)?
            .into_iter()
            .map(|(rel, raw)| parse_task_note(&self.vault_path, &self.vault_name, &rel, &raw))
            .collect()
    }

    pub fn list_task_notes(&self) -> anyhow::Result<Vec<TaskNoteDetail>> {
        self.list_notes_in(&self.layout.tasks_dir)
    }

    pub fn list_project_notes(&self) -> anyhow::Result<HashMap<String, ProjectMeta>> {
        static DEPENDS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\*\*Зависит от:\*\*(.+)").unwrap());
        static WIKI: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\[([^\]|]+)").unwrap());
        static FIRST_H: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^#.*$").unwrap());
        static PARA: Lazy<Regex> = Lazy::new(|| Regex::new(r"\r?\n\r?\n").unwrap());
        let mut out = HashMap::new();
        for (rel, raw) in self.read_markdown_dir(&self.layout.projects_dir)? {
            let (data, content) = parse_matter(&raw)?;
            let depends_line = DEPENDS.captures(&content).map(|c| c[1].to_string()).unwrap_or_default();
            let depends_on = WIKI.captures_iter(&depends_line).map(|c| c[1].trim().to_string()).collect();
            let without_heading = FIRST_H.replace(&content, "");
            let summary = PARA
                .split(&without_heading)
                .map(str::trim)
                .find(|p| !p.is_empty() && !p.starts_with("**") && !p.starts_with('#'))
                .map(plain_text);
            let stack = match field(&data, "stack") {
                Some(Yaml::Sequence(s)) => s.iter().map(|x| js_string(x).unwrap_or_else(|| "null".into())).collect(),
                _ => vec![],
            };
            let name = Path::new(&rel).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.insert(
                name,
                ProjectMeta {
                    obsidian_url: self.url(&rel),
                    rel_path: rel,
                    kind: yaml_str(field(&data, "kind")),
                    stack,
                    pm: yaml_str(field(&data, "pm")),
                    depends_on,
                    summary,
                },
            );
        }
        Ok(out)
    }

    pub fn read_plan(&self) -> anyhow::Result<Option<PlanDoc>> {
        let plan = &self.layout.plan_file;
        let abs = self.abs(plan);
        if !abs.exists() {
            return Ok(None);
        }
        let (data, content) = parse_matter(&std::fs::read_to_string(abs)?)?;
        Ok(Some(PlanDoc {
            rel_path: plan.clone(),
            obsidian_url: self.url(plan),
            updated: yaml_str(field(&data, "updated")),
            body: content.trim().to_string(),
        }))
    }

    /// Заметка задачи рабочего проекта: тот же каркас, что у заметки задачи Redmine, без Redmine.
    pub fn create_work_note(&self, dir: &str, title: &str, links: &WorkNoteLinks, context: &str) -> anyhow::Result<TaskNote> {
        let name = safe_file_name(title);
        let file_name = format!("{}.md", if name.is_empty() { "Задача" } else { &name });
        let rel = format!("{dir}/{file_name}");
        let abs = self.abs(&rel);
        if abs.exists() {
            bail!("Файл уже существует: {rel}");
        }
        let mut fm: Vec<String> = vec!["type: task".into()];
        if let Some(i) = links.issue.filter(|i| *i != 0) {
            fm.push(format!("issue: {i}"));
        }
        if let Some(a) = links.agtx.as_deref().filter(|a| !a.is_empty()) {
            fm.push(format!("agtx: {}", quote_yaml(a)));
        }
        if let Some(t) = links.board.as_deref().filter(|t| !t.is_empty()) {
            fm.push(format!("board: {}", quote_yaml(t)));
        }
        if let Some(b) = links.bug.filter(|b| *b != 0) {
            fm.push(format!("bug: {b}"));
        }
        fm.push(format!("branch: {}", links.branch.as_deref().filter(|b| !b.is_empty()).map(quote_yaml).unwrap_or_default()));
        fm.push("status: новая".into());
        fm.push(format!("updated: {}", today()));
        fm.push("tags: [task]".into());
        let ctx = context.trim();
        let text = format!(
            "---\n{}\n---\n# {title}\n\n## Контекст\n{}\n\n## Разбор по коду\n-\n\n## План\n-\n\n## Открытые вопросы\n-\n\n## Что сделано\n-\n",
            fm.join("\n"),
            if ctx.is_empty() { "-" } else { ctx }
        );
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&abs, text)?;
        match self.list_notes_in(dir)?.into_iter().find(|n| n.note.rel_path == rel) {
            Some(n) => Ok(n.note),
            None => bail!("Заметка создана, но не прочиталась"),
        }
    }

    /// Заметка в формате task-intake-workflow; связывает её с проектами и «Планом работ».
    pub fn create_task_note(&self, input: NewNote<'_>) -> anyhow::Result<TaskNote> {
        let issue = input.issue;
        let name = safe_file_name(&input.title);
        let file_name = format!("{} {}.md", issue.id, if name.is_empty() { "Задача" } else { &name });
        let rel = format!("{}/{file_name}", self.layout.tasks_dir);
        let abs = self.abs(&rel);
        if let Some(existing) = self.list_task_notes()?.into_iter().find(|n| n.note.task_id == Some(issue.id)) {
            bail!("Заметка уже есть: {}", existing.note.rel_path);
        }
        if abs.exists() {
            bail!("Файл уже существует: {rel}");
        }
        let kind = kind_of(&issue.tracker);
        let projects = input.projects.iter().map(|p| format!("\"[[{p}]]\"")).collect::<Vec<_>>().join(", ");
        let description = input.description.trim().replace("\r\n", "\n");
        let quoted = if description.is_empty() {
            "> Описания нет.".to_string()
        } else {
            description.split('\n').map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n")
        };
        let vectors = if issue.vectors.is_empty() { String::new() } else { format!(", вектор {}", issue.vectors.join(" · ")) };
        let text = format!(
            "---\ntype: task\ntask_id: {id}\nkind: {kind}\nstatus: новая\nprojects: [{projects}]\nbranch: {branch}\nupdated: {today}\ntags: [task]\n---\n# {id} — {title}\n\n## Контекст\nRedmine: {url}. {tracker}, статус «{status}», автор {author}{vectors}.\n\n{quoted}\n\n## Разбор по коду\n-\n\n## План\n-\n\n## Открытые вопросы\n-\n\n## MR\nПока не создан.\n",
            id = issue.id,
            branch = input.branch.as_deref().map(quote_yaml).unwrap_or_default(),
            today = today(),
            title = input.title,
            url = issue.url,
            tracker = issue.tracker,
            status = issue.status.name,
            author = issue.author,
        );
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&abs, text)?;
        let note_link = file_name.strip_suffix(".md").unwrap_or(&file_name).to_string();
        for p in &input.projects {
            self.link_from_project(p, &note_link)?;
        }
        if input.add_to_plan {
            self.add_to_plan(issue.id, &note_link, &kind, &input.projects, input.branch.as_deref())?;
        }
        match self.list_task_notes()?.into_iter().find(|n| n.note.rel_path == rel) {
            Some(n) => Ok(n.note),
            None => bail!("Заметка создана, но не прочиталась"),
        }
    }

    fn link_from_project(&self, project: &str, note_link: &str) -> anyhow::Result<()> {
        let abs = self.abs(&format!("{}/{project}.md", self.layout.projects_dir));
        if !abs.exists() {
            return Ok(());
        }
        let content = std::fs::read_to_string(&abs)?;
        if content.contains(&format!("[[{note_link}]]")) {
            return Ok(());
        }
        std::fs::write(&abs, insert_into_section(&content, "Задачи", &format!("- [[{note_link}]]")))?;
        Ok(())
    }

    fn add_to_plan(&self, id: i64, note_link: &str, kind: &str, projects: &[String], branch: Option<&str>) -> anyhow::Result<()> {
        let abs = self.abs(&self.layout.plan_file);
        if !abs.exists() {
            return Ok(());
        }
        let content = std::fs::read_to_string(&abs)?;
        if content.contains(&format!("[[{note_link}|")) || content.contains(&format!("[[{note_link}]]")) {
            return Ok(());
        }
        let linked = projects.iter().map(|p| format!("[[{p}]]")).collect::<Vec<_>>().join(" + ");
        let mut parts = vec![
            format!("**[[{note_link}|{id}]]**"),
            kind.to_string(),
            if linked.is_empty() { "проекты не определены".into() } else { linked },
        ];
        if let Some(b) = branch {
            parts.push(format!("`{b}`"));
        }
        let line = format!("- [ ] {}\n  🆕 Заведена из S.L.V.S., разбор не сделан.", parts.join(" · "));
        std::fs::write(&abs, insert_into_section(&content, "Очередь", &line))?;
        Ok(())
    }
}

/// Наблюдение за папкой (рекурсивно) или файлом с дебаунсом. `filter` получает путь
/// относительно `root`; `false` — событие пропускается. Возвращает «стоп» (drop наблюдателя).
pub fn watch_path(
    root: &Path,
    recursive: bool,
    debounce: Duration,
    filter: impl Fn(&Path) -> bool + Send + 'static,
    on_change: impl Fn() + Send + Sync + 'static,
) -> Option<Box<dyn FnOnce() + Send>> {
    use notify::{RecursiveMode, Watcher};
    if !root.exists() {
        return None;
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let root_owned = root.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        // Чтение файла (открытие/закрытие без записи) — не изменение: иначе чтение заметок
        // при ответе на запрос порождает tasks-changed, клиенты перечитывают — замкнутый круг.
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        if event.paths.iter().any(|p| filter(p.strip_prefix(&root_owned).unwrap_or(p))) || event.paths.is_empty() {
            let _ = tx.send(());
        }
    })
    .ok()?;
    let mode = if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
    watcher.watch(root, mode).ok()?;
    let task = tokio::spawn(async move {
        while rx.recv().await.is_some() {
            // Дебаунс: ждём тишины.
            loop {
                match tokio::time::timeout(debounce, rx.recv()).await {
                    Ok(Some(())) => continue,
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
            on_change();
        }
    });
    Some(Box::new(move || {
        drop(watcher);
        task.abort();
    }))
}

/// Изменения в волте; служебные `.obsidian` и `.trash` пропускаем.
pub fn watch_vault(vault: &Path, on_change: impl Fn() + Send + Sync + 'static) -> Option<Box<dyn FnOnce() + Send>> {
    watch_path(
        vault,
        true,
        Duration::from_millis(400),
        |rel| {
            let s = rel.to_string_lossy();
            !(s.starts_with(".obsidian") || s.starts_with(".trash"))
        },
        on_change,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\ntype: task\ntask_id: 12345\nkind: фича\nstatus: в работе\nprojects: [\"[[client]]\", \"[[server]]\"]\nbranch: feat/12345-x\nupdated: 2026-10-16\n---\n# 12345 — Иконка\n\n## Контекст\nRedmine: https://red/issues/12345.\n- ⚠️ **Осторожно** с API\n\n## Разбор по коду\n- client/src/a.ts\n\n## План\n-\n\n## Открытые вопросы\n- Нет.\n- Что с мобилкой?\n\n## MR\nhttps://git/x/-/merge_requests/12 и https://git/x/-/merge_requests/new?a=1\n";

    #[test]
    fn frontmatter_split() {
        let (fm, body) = split_frontmatter("---\na: 1\n---\nbody\n");
        assert_eq!(fm, Some("\na: 1"));
        assert_eq!(body, "body\n");
        assert_eq!(split_frontmatter("no fm"), (None, "no fm"));
        assert_eq!(split_frontmatter("----\nx"), (None, "----\nx"));
    }

    #[test]
    fn parses_task_note() {
        let n = parse_task_note("/v", "Vault", "Acme/задачи/12345 Иконка.md", NOTE).unwrap();
        let t = &n.note;
        assert_eq!(t.task_id, Some(12345));
        assert_eq!(t.title, "Иконка");
        assert_eq!(t.projects, vec!["client", "server"]);
        assert_eq!(t.branches, vec!["feat/12345-x"]);
        assert_eq!(t.updated.as_deref(), Some("2026-10-16"));
        assert_eq!(t.kind.as_deref(), Some("фича"));
        assert_eq!(t.mr_links, vec!["https://git/x/-/merge_requests/12"]);
        assert_eq!(t.open_questions, vec!["Что с мобилкой?"]);
        assert_eq!(t.warnings, vec!["⚠️ Осторожно с API"]);
        assert!(t.has_analysis);
        assert_eq!(t.abs_path, "/v/Acme/задачи/12345 Иконка.md");
        assert_eq!(
            t.obsidian_url,
            "obsidian://open?vault=Vault&file=Acme%2F%D0%B7%D0%B0%D0%B4%D0%B0%D1%87%D0%B8%2F12345%20%D0%98%D0%BA%D0%BE%D0%BD%D0%BA%D0%B0"
        );
        assert!(n.body.starts_with("# 12345"));
    }

    #[test]
    fn note_without_analysis_and_links() {
        let raw = "---\nissue: \"12\"\nagtx: abc\nbug: 3\nbranch:\n---\n## План\n-\n";
        let n = parse_task_note("/v", "V", "M/Задача.md", raw).unwrap().note;
        assert_eq!((n.issue, n.agtx_id.as_deref(), n.bug), (Some(12), Some("abc"), Some(3)));
        assert!(n.branches.is_empty());
        assert!(!n.has_analysis);
        assert_eq!(n.task_id, None);
        assert_eq!(n.title, "Задача");
    }

    #[test]
    fn section_insert() {
        let c = "# P\n\n## Задачи\n- [[a]]\n\n## Другое\nx";
        assert_eq!(insert_into_section(c, "Задачи", "- [[b]]"), "# P\n\n## Задачи\n- [[a]]\n- [[b]]\n\n## Другое\nx");
        assert_eq!(insert_into_section("# P\n", "Очередь", "- x"), "# P\n\n## Очередь\n- x\n");
    }

    #[test]
    fn helpers() {
        assert_eq!(strip_wikilink("[[12350 Veo|12350]]"), "12350 Veo");
        assert_eq!(safe_file_name("a/b: c?  d"), "a b c d");
        assert_eq!(quote_yaml("feat/1-x"), "feat/1-x");
        assert_eq!(quote_yaml("с пробелом"), "\"с пробелом\"");
        assert_eq!(plain_text("**Сервис** [[a|б]] и [x](y) `код`"), "Сервис б и x код");
    }

    #[test]
    fn creates_work_note_and_project_meta() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path().join("Vault");
        std::fs::create_dir_all(vault.join("P")).unwrap();
        std::fs::write(vault.join("P/client.md"), "---\nkind: app\nstack: [ts, react]\n---\n# client\n\n**Зависит от:** [[server]], [[ui]]\n\nКлиент **панели**.\n").unwrap();
        let layout = VaultLayout { tasks_dir: "T".into(), projects_dir: "P".into(), plan_file: "Plan.md".into() };
        let o = Obsidian::new(&vault.to_string_lossy(), &layout);
        let meta = o.list_project_notes().unwrap();
        let m = &meta["client"];
        assert_eq!(m.depends_on, vec!["server", "ui"]);
        assert_eq!(m.summary.as_deref(), Some("Клиент панели."));
        assert_eq!(m.stack, vec!["ts", "react"]);
        let links = WorkNoteLinks { issue: Some(5), branch: Some("fix/x".into()), ..Default::default() };
        let note = o.create_work_note("M/задачи", "Баг: «X»", &links, "ctx").unwrap();
        assert_eq!(note.issue, Some(5));
        assert_eq!(note.branches, vec!["fix/x"]);
        assert!(o.create_work_note("M/задачи", "Баг: «X»", &links, "").is_err());
        assert!(o.read_plan().unwrap().is_none());
    }
}
