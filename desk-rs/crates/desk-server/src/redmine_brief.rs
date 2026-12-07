//! Задача Redmine для агента: описание, комментарии и вложения — в системный промпт сессии.
//!
//! Раньше чат задачи Redmine получал только сводку (`tasks::task_context`: тема, статус, ссылка) и
//! только в первом сообщении, а новый разговор (запрос больше 4 МиБ, смена модели, перезапуск MCP)
//! терял и её. Теперь задача кладётся в системный промпт при каждом запуске сессии (новый чат,
//! `--resume`, новый разговор с передачей дел), агенту доски — тоже, свежая из Redmine. Не
//! загрузилась — агенту прямо сказано почему и чем взять (`redmine_issue` MCP `slvs`), владельцу —
//! заметка в ленте чата или в истории задачи доски. Ключ Redmine в тексты не попадает.

use std::time::Duration;

use serde_json::{json, Value};

use crate::claude_api::SessionSetup;
use crate::desk::Desk;
use crate::redmine::Redmine;
use crate::types::RedmineIssueDetail;

/// Имя инструмента MCP `slvs` и его полное имя для `allowedTools`.
pub const TOOL_NAME: &str = "redmine_issue";
pub const TOOL: &str = "mcp__slvs__redmine_issue";
/// Описание в системном промпте не длиннее (символов); полностью — инструментом.
pub const PROMPT_DESCRIPTION: usize = 20_000;
/// Комментариев в промпте (последние) и длина каждого.
const PROMPT_JOURNALS: usize = 10;
const PROMPT_JOURNAL_CLIP: usize = 1500;
/// Сколько ждать Redmine при запуске сессии (дальше — «не загрузилось», агент возьмёт сам).
const START_TIMEOUT: Duration = Duration::from_secs(12);

fn clip(s: &str, n: usize) -> (String, bool) {
    let s = s.trim();
    if s.chars().count() <= n {
        (s.to_string(), false)
    } else {
        (s.chars().take(n).collect(), true)
    }
}

/// Задача Redmine проекта `pid` (у каждого проекта свой Redmine, `Desk::redmine_for`).
pub async fn load(desk: &Desk, pid: &str, id: i64) -> Result<RedmineIssueDetail, String> {
    match desk.redmine_for(pid) {
        Some(r) => load_with(&r, id).await,
        None => Err(format!("у проекта {pid} Redmine выключен")),
    }
}

/// Задача Redmine: из кэша, при ошибке — ещё раз мимо кэша (ключа не было — сначала поиск ключа
/// заново: при старте панели входная оболочка могла ещё не отдать `REDMINE_API_KEY`).
pub async fn load_with(redmine: &Redmine, id: i64) -> Result<RedmineIssueDetail, String> {
    match redmine.issue_detail(id, false).await {
        Ok(d) => Ok(d),
        Err(e) => {
            let text = format!("{e:#}");
            // Таймаут повторять незачем — ещё 20 с ожидания.
            if text.contains("не ответил") {
                return Err(text);
            }
            if text.contains("Не найден ключ") {
                redmine.reload_settings();
            }
            redmine.issue_detail(id, true).await.map_err(|e| format!("{e:#}"))
        }
    }
}

/// [`load`] не дольше `limit`.
pub async fn load_within(desk: &Desk, pid: &str, id: i64, limit: Duration) -> Result<RedmineIssueDetail, String> {
    match tokio::time::timeout(limit, load(desk, pid, id)).await {
        Ok(r) => r,
        Err(_) => Err(format!("Redmine не ответил за {} с: нет сети или VPN?", limit.as_secs())),
    }
}

/// Как показывать задачу.
#[derive(Debug, Clone, Copy)]
pub struct View {
    /// Предел описания (символов), `None` — целиком.
    pub description: Option<usize>,
    /// Последних комментариев, `None` — все.
    pub journals: Option<usize>,
    /// Предел одного комментария.
    pub journal_clip: usize,
    /// Описание уже есть выше (в описании задачи доски) — не повторять.
    pub skip_description: bool,
}

impl View {
    pub const PROMPT: View = View { description: Some(PROMPT_DESCRIPTION), journals: Some(PROMPT_JOURNALS), journal_clip: PROMPT_JOURNAL_CLIP, skip_description: false };
    pub const FULL: View = View { description: None, journals: None, journal_clip: 8000, skip_description: false };
}

/// Задача текстом: поля, описание, комментарии, вложения (`attachment_paths` — скачанные файлы).
pub fn render(d: &RedmineIssueDetail, view: View, attachment_paths: &[String]) -> String {
    let i = &d.issue;
    let mut out = vec![format!("<redmine-issue id=\"{}\">", i.id), format!("Redmine issue #{} «{}»: {}", i.id, i.subject.trim(), i.url)];
    let mut meta = vec![
        i.tracker.clone(),
        format!("status «{}»", i.status.name),
        format!("priority {}", i.priority),
        format!("project {}", i.project),
        format!("author {}", i.author),
    ];
    if let Some(a) = &i.assigned_to {
        meta.push(format!("assignee {a}"));
    }
    if !i.vectors.is_empty() {
        meta.push(format!("vector {}", i.vectors.join(" · ")));
    }
    meta.push(format!("updated {}", i.updated_on));
    out.push(meta.join(", ") + ".");
    if let Some(t) = crate::ext::time_line(i) {
        out.push(t);
    }
    out.push(String::new());
    out.push("## Description".into());
    let body = d.description.trim();
    if body.is_empty() {
        out.push("(the issue has no description in Redmine — not a loading error; see the subject and comments)".into());
    } else if view.skip_description {
        out.push("(same as the task description above)".into());
    } else {
        let (text, cut) = match view.description {
            Some(n) => clip(body, n),
            None => (body.to_string(), false),
        };
        out.push(text);
        if cut {
            out.push(format!("… (clipped: {} of {} characters; full text — tool {TOOL_NAME}, id {})", view.description.unwrap_or(0), body.chars().count(), i.id));
        }
    }
    let notes: Vec<_> = d.journals.iter().filter(|j| !j.notes.trim().is_empty() || !j.changes.is_empty()).collect();
    if !notes.is_empty() {
        let take = view.journals.unwrap_or(notes.len()).min(notes.len());
        out.push(String::new());
        out.push(if take < notes.len() { format!("## Comments and changes (last {take} of {}; all — {TOOL_NAME})", notes.len()) } else { "## Comments and changes".into() });
        for j in &notes[notes.len() - take..] {
            let mut line = format!("- {} {}", j.created_on, j.user);
            if !j.changes.is_empty() {
                line.push_str(&format!(" [{}]", j.changes.join("; ")));
            }
            let (text, cut) = clip(&j.notes, view.journal_clip);
            if !text.is_empty() {
                line.push_str(&format!(":\n  {}", text.replace('\n', "\n  ")));
                if cut {
                    line.push('…');
                }
            }
            out.push(line);
        }
    }
    if !d.attachments.is_empty() {
        out.push(String::new());
        out.push("## Attachments".into());
        for a in &d.attachments {
            let path = attachment_paths.iter().find(|p| p.rsplit(['/', '\\']).next().is_some_and(|f| f.starts_with(&format!("{}-", a.id))));
            out.push(match path {
                Some(p) => format!("- {} ({} bytes, {}) — file: {p}", a.filename, a.size, a.content_type),
                None => format!("- {} ({} bytes, {}) — download: {TOOL_NAME} with download: true", a.filename, a.size, a.content_type),
            });
        }
    }
    out.push("</redmine-issue>".into());
    out.join("\n")
}

/// Задача не загрузилась: агенту — причина и чем взять самому (без выдумок).
pub fn failed(id: i64, reason: &str) -> String {
    format!(
        "<redmine-issue id=\"{id}\" loaded=\"false\">\nThe Redmine description did not load: {reason}\nRedmine issue #{id}: you have no description, comments or attachments right now. Get them with the tool {TOOL} (id: {id}) — it retries the request. If it fails too, tell the owner the description is unavailable and do not guess the task.\n</redmine-issue>"
    )
}

/// Заметка владельцу о незагруженном описании.
pub fn owner_note(id: i64, reason: &str) -> String {
    format!("Описание из Redmine не загрузилось (задача #{id}): {reason}. Агенту сказано об этом; он может запросить задачу инструментом {TOOL_NAME}.")
}

/// Номер задачи Redmine у сессии: проект с Redmine и ключ задачи — число.
pub fn issue_of(desk: &Desk, project_id: &str, task_key: Option<&str>) -> Option<i64> {
    if !enabled(desk, project_id) {
        return None;
    }
    task_key?.trim().parse::<i64>().ok().filter(|n| *n > 0)
}

/// Блок задачи Redmine в системный промпт чата задачи. `Some(причина)` — не загрузилась
/// (заметку владельцу ставит вызвавший, когда сессия уже есть: [`notify`]).
pub async fn apply(desk: &Desk, project_id: &str, task_key: Option<&str>, setup: &mut SessionSetup) -> Option<String> {
    let id = issue_of(desk, project_id, task_key)?;
    let (block, failure) = match load_within(desk, project_id, id, START_TIMEOUT).await {
        Ok(d) => (render(&d, View::PROMPT, &[]), None),
        Err(reason) => {
            tracing::warn!("Redmine #{id}: описание для сессии не загрузилось: {reason}");
            (failed(id, &reason), Some(reason))
        }
    };
    let board = if crate::board::native(&desk.config(), project_id) {
        format!("\nWhen creating a board task for this issue, pass redmine: {id} to create_task: the agent gets its description and comments.")
    } else {
        String::new()
    };
    setup.append = format!("{}\nYou are working on Redmine issue #{id}. It is below; get a fresh copy (new comments, full description, attachments) with the tool {TOOL}.{board}\n{block}", setup.append);
    failure.map(|r| owner_note(id, &r))
}

/// Заметка владельцу в ленте сессии, если описание не загрузилось.
pub async fn notify(desk: &Desk, session_id: &str, note: Option<String>) {
    if let Some(n) = note {
        let _ = desk.claude().post_notice(session_id, &n).await;
    }
}

/// Блок задачи Redmine для агента задачи доски (`task.redmine`); описание, совпадающее с описанием
/// задачи доски, не повторяется. Не загрузилась — запись в истории задачи (видна владельцу).
/// Последний загрузившийся блок задачи Redmine агента доски (проект, задача доски, номер Redmine).
type Blocks = std::sync::Mutex<std::collections::HashMap<(String, String, i64), String>>;

fn last_blocks() -> &'static Blocks {
    static B: std::sync::OnceLock<Blocks> = std::sync::OnceLock::new();
    B.get_or_init(Default::default)
}

pub async fn for_board_task(desk: &Desk, pid: &str, task_id: &str, issue: i64, task_description: &str) -> String {
    let key = (pid.to_string(), task_id.to_string(), issue);
    match load_within(desk, pid, issue, START_TIMEOUT).await {
        Ok(d) => {
            let body = d.description.trim();
            let mut view = View::PROMPT;
            view.skip_description = !body.is_empty() && task_description.contains(body);
            let block = format!("\nRedmine issue #{issue} (fresh from Redmine; refresh — {TOOL}):\n{}", render(&d, view, &[]));
            last_blocks().lock().unwrap_or_else(|e| e.into_inner()).insert(key, block.clone());
            block
        }
        // Redmine не ответил при перезапуске сессии: тот же блок, что в прошлый раз, — системный промпт
        // продолженного разговора не меняется, и кэш промптов не сбивается (агент возьмёт свежую задачу
        // инструментом).
        Err(reason) if last_blocks().lock().unwrap_or_else(|e| e.into_inner()).contains_key(&key) => {
            tracing::info!("Redmine #{issue}: не загрузилось для {task_id} ({reason}) — прежний блок");
            last_blocks().lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned().unwrap_or_default()
        }
        Err(reason) => {
            tracing::warn!("Redmine #{issue}: описание для задачи доски {task_id} не загрузилось: {reason}");
            desk.board.log(pid, task_id, "redmine", &owner_note(issue, &reason));
            format!("\n{}", failed(issue, &reason))
        }
    }
}

/// Инструмент `redmine_issue` для MCP `slvs`.
pub fn tool() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": "The whole, fresh Redmine issue: fields, unclipped description, all comments and changes, attachments. download: true — download attachments and return file paths.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": { "type": "integer", "description": "Redmine issue number (12345)" },
                "download": { "type": "boolean", "description": "download attachments (file paths in the reply)" }
            },
            "required": ["id"]
        }
    })
}

/// Есть ли у проекта Redmine (а у его сессий — блок задачи и инструмент).
pub fn enabled(desk: &Desk, pid: &str) -> bool {
    desk.redmine_for(pid).is_some()
}

/// Вызов `redmine_issue` из сессии проекта `pid` — его Redmine.
pub async fn call(desk: &Desk, pid: &str, a: &Value) -> anyhow::Result<Value> {
    let redmine = desk.redmine_for(pid).ok_or_else(|| anyhow::anyhow!("У проекта {pid} Redmine выключен"))?;
    let id = match a.get("id") {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
    .filter(|n| *n > 0)
    .ok_or_else(|| anyhow::anyhow!("Parameter id — the Redmine issue number — is required"))?;
    // Агент просит свежую: мимо кэша, при ошибке — `load` (повтор, поиск ключа заново).
    let d = match redmine.issue_detail(id, true).await {
        Ok(d) => d,
        Err(_) => load_with(&redmine, id).await.map_err(|e| anyhow::anyhow!("Описание из Redmine не загрузилось: {e}"))?,
    };
    let paths = if a.get("download").and_then(Value::as_bool) == Some(true) { crate::redmine_board::download_attachments_from(desk, pid, &redmine, &d).await } else { vec![] };
    Ok(Value::String(render(&d, View::FULL, &paths)))
}

#[cfg(test)]
mod tests;
