//! Короткие ответы MCP доски: `list_tasks` строкой на задачу, обрезка длинных текстов и сброс
//! слишком длинного ответа в файл (модели — начало, размер и путь). Ответ инструмента уходит в
//! контекст модели и перечитывается каждым следующим ходом: лишнее в нём — главный расход.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::bail;
use serde_json::{json, Value};

use super::store::{self, BoardFile, Task};
use crate::Desk;

/// Ответ длиннее (байт) — в файл, модели начало и путь.
pub const SPILL_AT: usize = 16_000;
/// Сколько начала ответа оставить при сбросе (байт).
const SPILL_HEAD: usize = 4_000;
/// Файлов сброса на проект: старые удаляются.
const SPILL_KEEP: usize = 30;
/// `list_tasks` по Done и «all» без своего `limit`.
const DONE_LIMIT: usize = 30;

pub const COLUMNS: [&str; 7] = ["active", "all", "backlog", "planning", "running", "review", "done"];

/// Параметры `list_tasks`.
#[derive(Debug, Clone, PartialEq)]
pub struct ListOpts {
    pub column: String,
    pub limit: Option<usize>,
    pub verbose: bool,
}

impl ListOpts {
    pub fn parse(a: &Value) -> anyhow::Result<Self> {
        let column = a.get("column").and_then(Value::as_str).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| "active".into());
        if !COLUMNS.contains(&column.as_str()) {
            bail!("column: {}", COLUMNS.join(" | "));
        }
        let limit = a.get("limit").and_then(Value::as_u64).map(|n| n.max(1) as usize);
        let limit = limit.or_else(|| matches!(column.as_str(), "done" | "all").then_some(DONE_LIMIT));
        Ok(Self { column, limit, verbose: a.get("verbose").and_then(Value::as_bool).unwrap_or(false) })
    }
}

/// Схема параметров `list_tasks` (куратор, чат, внешний агент).
pub fn list_props() -> Value {
    json!({
        "column": { "type": "string", "description": "active (default: all but Done) | all | backlog | planning | running | review | done" },
        "limit": { "type": "integer", "description": "max tasks (done/all: 30 by default)" },
        "verbose": { "type": "boolean", "description": "JSON with all fields instead of one line per task" },
    })
}

fn in_column(column: &str, t: &Task) -> bool {
    match column {
        "all" => true,
        "active" => t.status != "done",
        c => t.status == c,
    }
}

/// Задачи под фильтр в порядке доски и сколько отрезал `limit`.
pub fn pick<'a>(sorted: Vec<&'a Task>, o: &ListOpts) -> (Vec<&'a Task>, usize) {
    let mut v: Vec<&Task> = sorted.into_iter().filter(|t| in_column(&o.column, t)).collect();
    let cut = o.limit.map(|l| v.len().saturating_sub(l)).unwrap_or(0);
    v.truncate(v.len() - cut);
    (v, cut)
}

/// Текст в одну строку: переводы строк и повторные пробелы — одним пробелом.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Конец текста не длиннее `max` символов (свежее — в конце): «…» в начале.
pub fn clip_tail(text: &str, max: usize) -> String {
    let text = text.trim();
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    format!("…{}", text.chars().skip(n - max).collect::<String>())
}

/// Строка задачи: `#145 6be6fcff planning/working 30% high L opus·high — Заголовок | стоит: … | ждёт #3 | …`.
/// Заголовок и пояснения обрезаны; приоритет — только не обычный.
/// `own` — своя модель задачи (`task_models`): видна, пока агент не запущен.
pub fn task_line(idx: &HashMap<&str, &Task>, t: &Task, percent: Option<u8>, repo: bool, own: Option<&str>) -> String {
    let mut head = format!("#{} {} {}", t.number, t.id, t.status);
    if let Some(ps) = t.phase_status.as_deref().filter(|_| t.status != "done") {
        head.push('/');
        head.push_str(ps);
    }
    if let Some(p) = percent.filter(|p| *p > 0 && t.status != "done") {
        head.push_str(&format!(" {p}%"));
    }
    if t.priority != store::Priority::Normal {
        head.push(' ');
        head.push_str(t.priority.as_str());
    }
    if let Some(s) = super::schedule::size_of(t) {
        head.push(' ');
        head.push_str(&s);
    }
    // Модель и уровень рассуждения: запущенная модель, иначе выбранная; уровень — свой задачи.
    let model = t.launched_model.as_deref().filter(|m| !m.is_empty()).or(own.filter(|m| !m.is_empty()));
    let mode: Vec<&str> = model.into_iter().chain(t.effort.as_deref()).collect();
    if !mode.is_empty() {
        head.push(' ');
        head.push_str(&mode.join("·"));
    }
    head.push_str(" — ");
    head.push_str(&store::clip(&one_line(&t.title), 80));
    let mut parts: Vec<String> = Vec::new();
    if let Some(pr) = t.pr_number {
        parts.push(format!("PR #{pr}"));
    }
    if repo {
        if let Some(r) = &t.repo_name {
            parts.push(format!("repo {r}"));
        }
    }
    if t.status != "done" {
        let dormant = BoardFile::dormant_in(idx, t);
        if let Some(d) = &dormant {
            parts.push(format!("стоит: {}", store::clip(&one_line(d), 120)));
        } else if let Some(r) = t.blocked_reason.as_deref().filter(|_| t.phase_status.as_deref() == Some("blocked")) {
            parts.push(format!("ждёт: {}", store::clip(&one_line(r), 120)));
        }
        if let Some(p) = t.pending_phase.as_ref().filter(|p| **p != t.status) {
            parts.push(format!("→ {p}"));
        }
        let open: Vec<String> = t
            .deps
            .iter()
            .filter(|d| idx.get(d.as_str()).is_none_or(|x| x.status != "done"))
            .map(|d| idx.get(d.as_str()).map(|x| format!("#{}", x.number)).unwrap_or_else(|| format!("{d} (нет на доске)")))
            .collect();
        if !open.is_empty() {
            parts.push(format!("deps: {}", open.join(", ")));
        }
        if let Some(w) = t.sched.wait.as_deref().filter(|_| t.phase_status.as_deref() == Some("queued")) {
            parts.push(format!("wait: {}", store::clip(&one_line(w), 120)));
        }
        if t.sched.preplan && t.phase_status.as_deref() == Some("working") {
            parts.push("pre_plan".into());
        }
        let touches = super::schedule::estimate(t);
        if !touches.is_empty() {
            let more = touches.len().saturating_sub(3);
            let shown = touches.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            parts.push(if more > 0 { format!("touches: {shown} +{more}") } else { format!("touches: {shown}") });
        }
        if let Some(r) = &t.last_report {
            parts.push(format!("отчёт: {}", store::clip(&one_line(r), 100)));
        }
    }
    if parts.is_empty() {
        head
    } else {
        format!("{head} | {}", parts.join(" | "))
    }
}

/// `list_tasks` текстом: шапка со счётом по колонкам и строка на задачу.
pub fn list_text(b: &BoardFile, o: &ListOpts, percent: impl Fn(&str) -> Option<u8>, own: &std::collections::BTreeMap<String, String>) -> String {
    let idx = b.index();
    let (shown, cut) = pick(b.sorted(), o);
    let mut repos: Vec<&str> = b.tasks.iter().filter_map(|t| t.repo_name.as_deref()).collect();
    repos.sort_unstable();
    repos.dedup();
    let count = |s: &str| b.tasks.iter().filter(|t| t.status == s).count();
    let mut out = format!(
        "Задачи ({}): {}{}. На доске: backlog {} · planning {} · running {} · review {} · done {}.",
        o.column,
        shown.len(),
        if cut > 0 { format!(", ещё {cut} за limit") } else { String::new() },
        count("backlog"),
        count("planning"),
        count("running"),
        count("review"),
        count("done"),
    );
    if o.column == "active" {
        out.push_str(" Done скрыты: column=done.");
    }
    for t in shown {
        out.push('\n');
        out.push_str(&task_line(&idx, t, percent(&t.id), repos.len() > 1, own.get(&t.id).map(String::as_str)));
    }
    out
}

/// Ответ инструмента: длиннее `SPILL_AT` — целиком в файл `uploads/<проект>/board/mcp-out/`,
/// модели начало, размер и путь (дальше — Read/Grep по файлу).
pub fn spill(desk: &Desk, pid: &str, tool: &str, text: String) -> String {
    if text.len() <= SPILL_AT {
        return text;
    }
    let dir = crate::uploads::uploads_dir(&desk.paths.data_dir, pid).join("board").join("mcp-out");
    let kb = text.len().div_ceil(1024);
    match write_spill(&dir, tool, &text) {
        Ok(path) => format!("{}\n…\n[ответ {tool} — {kb} КБ, выше только начало; целиком: {} (Read/Grep)]", head(&text, SPILL_HEAD), path.display()),
        Err(e) => format!("{}\n…\n[ответ {tool} — {kb} КБ, обрезан; файл не записан: {e}]", head(&text, SPILL_HEAD)),
    }
}

/// Начало текста не длиннее `max` байт — по последнюю целую строку, если она не слишком рано.
fn head(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = &text[..end];
    match cut.rfind('\n') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => cut,
    }
}

fn write_spill(dir: &Path, tool: &str, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name: String = tool.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' }).collect();
    // Время и счётчик: два сброса за одну миллисекунду не затирают друг друга.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 1_000_000;
    let path = dir.join(format!("{}-{seq:06}-{name}.txt", chrono::Utc::now().format("%Y%m%d-%H%M%S%.3f")));
    std::fs::write(&path, text)?;
    // Имена начинаются со времени: по имени — от старых к новым.
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "txt")).collect();
    files.sort();
    for old in files.iter().take(files.len().saturating_sub(SPILL_KEEP)) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}
