//! Задачи Redmine на своей доске проекта с Redmine: «На доску» (`/api/p/:pid/redmine/:id/board`),
//! номер Redmine у задачи, вложения. И репозитории прежней доски agtx по задачам Redmine
//! (`redmineBoard.agtx` / `legacyAgtx.redmineBoard.agtx`): из них проект с Redmine без своих `repos`
//! берёт репозитории, а `board/migrate.rs` один раз переносит задачи agtx.

use std::collections::HashSet;
use std::path::Path;

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::config::{DeskConfig, ProjectHints};
use crate::desk::Desk;
use crate::types::{AgtxTask, RedmineIssue, RedmineIssueDetail, TaskNote};

/// Префикс id проекта agtx репозитория прежней доски (внутренний, в списке проектов его нет).
pub const PREFIX: &str = crate::ext::REDMINE_PREFIX;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardRepo {
    pub name: String,
    pub path: String,
}

/// Прежняя доска agtx по задачам Redmine (`redmineBoard.agtx`): остались только её репозитории.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BoardConfig {
    pub repos: Vec<BoardRepo>,
}

/// Репозитории из `projectHints` в порядке появления: векторы, проекты Redmine, ключевые слова.
pub fn hint_repos(hints: &ProjectHints) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for list in hints.vectors.values().chain(hints.redmine_projects.values()).chain(hints.keywords.values()) {
        for r in list {
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
    }
    out
}

fn is_git(path: &str) -> bool {
    Path::new(path).join(".git").exists()
}

/// Репозитории `redmineBoard.agtx`: `repos` (имена в `reposRoot` или пути), иначе — из `projectHints`;
/// только git-репозитории.
pub fn from_config(v: &Value, repos_root: &str, hints: &ProjectHints, ignore: &[String], home: &Path) -> BoardConfig {
    let explicit: Option<Vec<String>> =
        v.get("repos").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());
    let names = explicit.unwrap_or_else(|| hint_repos(hints));
    let mut repos: Vec<BoardRepo> = Vec::new();
    for entry in names {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        // Имя — папка в reposRoot; путь (с `/` или `~`) — как есть.
        let path = if entry.contains('/') || entry.starts_with('~') {
            crate::config::resolve_path(entry, home)
        } else {
            crate::config::path_string(&Path::new(repos_root).join(entry))
        };
        let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.is_empty() || ignore.contains(&name) || repos.iter().any(|r| r.name == name) {
            continue;
        }
        if !is_git(&path) {
            tracing::debug!("доска задач Redmine: {path} не git-репозиторий — пропущен");
            continue;
        }
        repos.push(BoardRepo { name, path });
    }
    BoardConfig { repos }
}

pub fn project_id(repo: &str) -> String {
    format!("{PREFIX}{repo}")
}

/// Проект, чья это доска (`board_project`; по умолчанию — главный).
pub fn board_pid(config: &DeskConfig) -> &str {
    config.board_project.as_deref().or(config.redmine_project().map(|p| p.id.as_str())).unwrap_or(&config.main_project.id)
}

/// Redmine проекта доски.
pub fn board_redmine(desk: &Desk) -> crate::desk::RedmineRef<'_> {
    desk.redmine_for(board_pid(&desk.config())).unwrap_or(crate::desk::RedmineRef::Main(&desk.redmine))
}

static TITLE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*#(\d{1,7})\b").unwrap());
static DESC_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"Redmine #(\d{1,7})\b").unwrap());

/// Номер задачи Redmine у карточки: заголовок `#123 …` (так его ставит «На доску») или строка
/// `Задача Redmine #123` в описании.
pub fn redmine_of(task: &AgtxTask) -> Option<i64> {
    redmine_in(&task.title, task.description.as_deref())
}

/// Номер Redmine по заголовку (`#123 …`) или описанию (`Redmine #123`).
pub fn redmine_in(title: &str, description: Option<&str>) -> Option<i64> {
    TITLE_RE.captures(title).or_else(|| description.and_then(|d| DESC_RE.captures(d))).and_then(|c| c[1].parse().ok())
}

// ---------- Redmine ----------

/// Какие репозитории предложить для задачи Redmine (векторы, проект Redmine, ключевые слова).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoChoice {
    pub suggested: Vec<String>,
    pub available: Vec<String>,
    /// Не ровно один репозиторий: пусть выберет владелец.
    pub ambiguous: bool,
}

/// Подходящие задаче Redmine репозитории из `available` (по вектору, проекту Redmine, словам).
pub fn pick_from(issue: &RedmineIssue, available: Vec<String>, hints: &ProjectHints) -> RepoChoice {
    let set: HashSet<String> = available.iter().cloned().collect();
    let suggested = crate::tasks::guess_projects(Some(issue), &set, hints);
    RepoChoice { ambiguous: suggested.len() != 1, suggested, available }
}

pub fn redmine_title(issue: &RedmineIssue) -> String {
    format!("#{} {}", issue.id, issue.subject.trim())
}

const MAX_DESCRIPTION: usize = 6000;

/// Описание задачи доски из задачи Redmine: ссылка, поля, заметка, текст, вложения.
pub fn redmine_description(d: &RedmineIssueDetail, note: Option<&TaskNote>, attachment_paths: &[String]) -> String {
    let i = &d.issue;
    let mut lines = vec![format!("Задача Redmine #{}: {}", i.id, i.url)];
    let mut meta = vec![i.tracker.clone(), format!("статус «{}»", i.status.name), format!("приоритет {}", i.priority)];
    if !i.vectors.is_empty() {
        meta.push(format!("вектор {}", i.vectors.join(" · ")));
    }
    lines.push(meta.join(", ") + ".");
    if let Some(n) = note {
        lines.push(format!("Заметка задачи: {} ({})", n.abs_path, n.obsidian_url));
    }
    let body = d.description.trim();
    if !body.is_empty() {
        let clipped: String = body.chars().take(MAX_DESCRIPTION).collect();
        lines.push(String::new());
        lines.push(clipped);
        if body.chars().count() > MAX_DESCRIPTION {
            lines.push(format!("… (обрезано, полностью — в Redmine #{})", i.id));
        }
    }
    crate::uploads::with_attachments_block(&lines.join("\n"), attachment_paths)
}

// ---------- маршруты ----------

type ApiResult = Result<Response, ApiError>;

fn ok_json<T: Serialize>(v: T) -> ApiResult {
    Ok(Json(v).into_response())
}

fn body_json<T: serde::de::DeserializeOwned>(bytes: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))
}

// ---------- Redmine → доска ----------

fn note_of(desk: &Desk, id: i64) -> Option<TaskNote> {
    desk.obsidian.list_task_notes().ok()?.into_iter().map(|n| n.note).find(|n| n.task_id == Some(id))
}

fn parse_issue_id(s: &str) -> Result<i64, ApiError> {
    s.trim().parse::<i64>().ok().filter(|n| *n > 0).ok_or_else(|| ApiError::new(400, format!("Некорректный номер задачи: {s}")))
}

/// `GET /api/p/:pid/redmine/:id/board` — черновик задачи доски и выбор репозитория.
pub(crate) async fn redmine_preview(State(desk): State<AppState>, UrlPath((_pid, id)): UrlPath<(String, String)>) -> ApiResult {
    let id = parse_issue_id(&id)?;
    let pid = board_pid(&desk.config()).to_string();
    let ctx = crate::board::engine::ctx(&desk, &pid).map_err(|e| ApiError::new(400, format!("{e:#}")))?;
    let detail = board_redmine(&desk).issue_detail(id, false).await?;
    let note = note_of(&desk, id);
    let choice = pick_from(&detail.issue, ctx.repos.iter().map(|(n, _)| n.clone()).collect(), &desk.config().project_hints);
    let existing: Vec<Value> =
        desk.board.get(&pid).tasks.iter().filter(|t| t.redmine == Some(id)).map(|t| json!({ "id": t.id, "title": t.title, "status": t.status })).collect();
    ok_json(json!({
        "issue": detail.issue,
        "title": redmine_title(&detail.issue),
        "description": redmine_description(&detail, note.as_ref(), &[]),
        "attachments": detail.attachments,
        "note": note.map(|n| json!({ "path": n.abs_path, "obsidianUrl": n.obsidian_url })),
        "choice": choice,
        "existing": existing,
    }))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FromRedmineBody {
    repos: Option<Vec<String>>,
    title: Option<String>,
    description: Option<String>,
    /// Скачать вложения Redmine и дописать их пути (по умолчанию да).
    attachments: Option<bool>,
    model: Option<String>,
}

fn safe_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim_start_matches('.').to_string();
    if clean.is_empty() { "file".into() } else { clean }
}

/// Вложения задачи Redmine в `uploads/bothub/board/redmine-<id>/`.
pub(crate) async fn download_attachments(desk: &Desk, d: &RedmineIssueDetail) -> Vec<String> {
    download_attachments_from(desk, board_pid(&desk.config()), &board_redmine(desk), d).await
}

/// Вложения задачи Redmine проекта `pid` (его Redmine) в `uploads/<pid>/board/redmine-<id>/`.
pub(crate) async fn download_attachments_from(desk: &Desk, pid: &str, redmine: &crate::redmine::Redmine, d: &RedmineIssueDetail) -> Vec<String> {
    let dir = crate::uploads::uploads_dir(&desk.paths.data_dir, pid).join("board").join(format!("redmine-{}", d.issue.id));
    let mut paths = Vec::new();
    for a in &d.attachments {
        let file = dir.join(format!("{}-{}", a.id, safe_name(&a.filename)));
        if !file.exists() {
            let bytes = match redmine.fetch_attachment(a.id).await {
                Ok(r) if r.status().is_success() => r.bytes().await.ok(),
                _ => None,
            };
            let Some(bytes) = bytes else {
                tracing::warn!("Redmine #{}: вложение {} не скачалось", d.issue.id, a.filename);
                continue;
            };
            if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &bytes)).is_err() {
                continue;
            }
        }
        paths.push(file.to_string_lossy().into_owned());
    }
    paths
}

/// `POST /api/p/:pid/redmine/:id/board {repos}` — по задаче доски в каждом выбранном репозитории.
pub(crate) async fn redmine_create(State(desk): State<AppState>, UrlPath((_pid, id)): UrlPath<(String, String)>, body: Bytes) -> ApiResult {
    let id = parse_issue_id(&id)?;
    let body: FromRedmineBody = body_json(&body)?;
    let names = body.repos.unwrap_or_default();
    if names.is_empty() {
        return Err(ApiError::new(400, "Выберите репозиторий"));
    }
    // Своя доска проекта с Redmine: одна на все его репозитории, репозиторий — у задачи.
    let pid = board_pid(&desk.config()).to_string();
    let ctx = crate::board::engine::ctx(&desk, &pid).map_err(|e| ApiError::new(400, format!("{e:#}")))?;
    let repos = names
        .iter()
        .map(|n| {
            ctx.repo(n.trim()).map(|(name, _)| name.clone()).ok_or_else(|| {
                ApiError::new(400, format!("Нет репозитория {n} у проекта {}; есть: {}", ctx.name, ctx.repos.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let detail = board_redmine(&desk).issue_detail(id, false).await?;
    let paths = if body.attachments.unwrap_or(true) { download_attachments(&desk, &detail).await } else { vec![] };
    let title = body.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| redmine_title(&detail.issue));
    // Номер Redmine — в начале заголовка: по нему карточка находит задачу.
    let title = if TITLE_RE.is_match(&title) { title } else { format!("#{id} {title}") };
    let description = match body.description.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => crate::uploads::with_attachments_block(d, &paths),
        None => redmine_description(&detail, note_of(&desk, id).as_ref(), &paths),
    };
    let mut created = Vec::new();
    for r in &repos {
        let n = crate::board::engine::NewTask {
            title: title.clone(),
            description: description.clone(),
            saved: paths.clone(),
            repo: Some(r.clone()),
            model: body.model.clone(),
            source: "redmine".into(),
            redmine: Some(id),
            ..Default::default()
        };
        let t = crate::board::engine::create_task(&desk, &pid, n).await.map_err(|e| ApiError::new(400, format!("{e:#}")))?;
        tracing::info!("Redmine #{id}: задача {} на доске {pid} ({r})", t.id);
        created.push(json!({ "id": t.id, "repo": r }));
    }
    ok_json(json!({ "created": created }))
}

/// «На доску» из Redmine.
pub fn redmine_routes() -> Router<AppState> {
    Router::new().route("/api/p/{pid}/redmine/{id}/board", get(redmine_preview).post(redmine_create))
}

#[cfg(test)]
mod tests;
