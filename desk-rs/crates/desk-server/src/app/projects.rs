//! Проекты: список, статус источников, задачи, заметки, репозитории; MCP и навыки проекта.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::Router;
use serde_json::Value;

use crate::obsidian::WorkNoteLinks;
use crate::projects::{claude_setup, list_projects, require_work_project};
use crate::types::*;
use crate::work_tasks::{get_work_repos, get_work_task, repo_refs};

use super::{body_json, is_fresh, ok_json, ok_true, ApiError, ApiResult, AppState};

async fn projects(State(desk): State<AppState>) -> ApiResult {
    let mut counts = HashMap::new();
    for p in desk.config().all_projects() {
        // Проект с Redmine: репозитории — все папки `reposRoot` (снимок `git.rs`).
        let n = if p.redmine { desk.git.list_repo_names().map(|l| l.len()).unwrap_or(0) } else { repo_refs(p).len() };
        counts.insert(p.id.clone(), n);
    }
    let mut list = list_projects(&desk.config(), &counts);
    // Заглушка «Основной проект» чистого профиля не нужна, когда пользователь завёл свой проект.
    if let Some(stub) = crate::project_store::hidden_placeholder(&desk) {
        list.retain(|p| p.id != stub);
    }
    ok_json(list)
}

fn src(key: &str, label: &str, ok: bool, message: impl Into<String>) -> ProjectSourceStatus {
    ProjectSourceStatus { key: key.into(), label: label.into(), ok, message: message.into(), off: false }
}

async fn project_status(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    let cfg = desk.config();
    let project = require_work_project(&cfg, &pid)?;
    let l = cfg.lang;
    let mut sources = Vec::new();
    let repos = repo_refs(project);
    sources.push(src(
        "git",
        "Git",
        !repos.is_empty(),
        if repos.is_empty() { l.tr("Репозиториев не найдено", "No repositories found").to_string() } else { format!("{} {}", repos.len(), l.tr("репозиториев", "repositories")) },
    ));
    // GitHub — из локальной копии (синхронизация фоном), без запроса к gh на открытие проекта.
    if let Some(g) = &project.github {
        let ext = crate::work_sync::load_external(&desk.paths.data_dir, &project.id);
        let (ok, message) = match (&ext.error, &ext.synced_at) {
            (Some(e), _) => (false, format!("{g}: {e}")),
            (None, Some(at)) => (true, format!("{g}: {} {at} · issues {}, PR {}", l.tr("копия от", "copy from"), ext.issues.len(), ext.prs.len())),
            (None, None) => (true, format!("{g}: {}", l.tr("синхронизация ещё не прошла", "not synced yet"))),
        };
        sources.push(src("github", "GitHub", ok, message));
    }
    if crate::board::native(&desk.config(), &project.id) {
        let b = desk.board.get(&project.id);
        let working = b.tasks.iter().filter(|t| t.phase_status.as_deref() == Some("working")).count();
        sources.push(src("agtx", l.tr("Доска", "Board"), true, format!("{} {} · {} {working}", l.tr("Своя доска · задач", "Own board · tasks"), b.tasks.len(), l.tr("в работе", "running"))));
    }
    if let Some(b) = project.bugs_file.as_ref().filter(|_| !crate::board::native(&desk.config(), &project.id)) {
        let ok = std::path::Path::new(b).exists();
        sources.push(src("bugs", l.tr("Баги", "Bugs"), ok, if ok { b.clone() } else { format!("{} {b}", l.tr("Нет файла", "No file")) }));
    }
    if let Some(n) = &project.notes_dir {
        sources.push(src("notes", "Obsidian", desk.obsidian.exists(), format!("{} «{}», {} «{n}»", l.tr("Волт", "Vault"), desk.obsidian.vault_name, l.tr("папка", "folder"))));
    }
    let setup = claude_setup(&desk.config(), &project.id)?;
    sources.push(src("claude", "Claude", std::path::Path::new(&setup.cwd).exists(), format!("{} {}", l.tr("Рабочая папка", "Working folder"), setup.cwd)));
    ok_json(ProjectStatus { id: project.id.clone(), sources })
}

async fn project_tasks(State(desk): State<AppState>, Path(pid): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let cfg = desk.config();
    let project = require_work_project(&cfg, &pid)?;
    // Только локальное хранилище: «Обновить» (`fresh`) запускает синхронизацию фоном.
    ok_json(crate::work_sync::page(&desk, project, is_fresh(&q)).await?)
}

/// `POST /api/p/:pid/tasks/sync` — подтянуть GitHub и ветки сейчас (фоном; итог — событием).
async fn project_tasks_sync(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    let project = require_work_project(&desk.config(), &pid)?.clone();
    let d = desk.clone();
    tokio::spawn(async move { crate::work_sync::rebuild(&d, &project, true).await });
    ok_true()
}

async fn project_task(State(desk): State<AppState>, Path(pid): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let cfg = desk.config();
    let project = require_work_project(&cfg, &pid)?;
    let key = q.get("key").cloned().unwrap_or_default();
    ok_json(get_work_task(&desk, project, &key, is_fresh(&q)).await?)
}

async fn project_task_note(
    State(desk): State<AppState>,
    Path(pid): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> ApiResult {
    let cfg = desk.config();
    let project = require_work_project(&cfg, &pid)?;
    let Some(notes_dir) = &project.notes_dir else { return Err(ApiError::new(400, "У проекта нет папки заметок (notesDir)")) };
    let task = get_work_task(&desk, project, q.get("key").map(String::as_str).unwrap_or(""), false).await?.task;
    // Тело необязательно (заголовок — из задачи), но присланное кривым — ошибка клиента, а не молча заголовок задачи.
    let body: Option<Value> = if body.iter().all(u8::is_ascii_whitespace) { None } else { Some(body_json(&body)?) };
    let title = body
        .and_then(|v| v.get("title").and_then(Value::as_str).map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or(task.title.clone());
    let context = [
        task.issue.as_ref().map(|i| format!("Issue: {}\n\n{}", i.url, i.body)),
        task.pr.as_ref().map(|p| format!("PR: {}", p.url)),
        task.agtx.as_ref().map(|a| format!("Доска agtx: {}\n\n{}", a.title, a.description.clone().unwrap_or_default())),
        task.board.as_ref().map(|m| format!("Доска проекта: задача #{} «{}»\n\n{}", m.number, task.title, m.description)),
        task.bug.as_ref().map(|b| format!("Баг №{} ({}): {}\nГде: {}\nСтатус: {}", b.number, b.date, b.title, b.where_, b.status)),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n");
    let links = WorkNoteLinks {
        issue: task.issue.as_ref().map(|i| i.number),
        agtx: task.agtx.as_ref().map(|a| a.id.clone()),
        board: task.board.as_ref().map(|m| m.id.clone()),
        bug: task.bug.as_ref().map(|b| b.number),
        branch: task
            .branches
            .first()
            .map(|b| b.branch.clone())
            .or_else(|| task.agtx.as_ref().and_then(|a| a.branch.clone()))
            .or_else(|| task.board.as_ref().and_then(|m| m.branch.clone()))
            .or_else(|| task.pr.as_ref().map(|p| p.branch.clone())),
    };
    let note = desk.obsidian.create_work_note(notes_dir, &title, &links, &context)?;
    desk.bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Vault, project: Some(project.id.clone()) });
    ok_json(note)
}

async fn project_repos(State(desk): State<AppState>, Path(pid): Path<String>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let cfg = desk.config();
    let project = require_work_project(&cfg, &pid)?;
    ok_json(get_work_repos(&desk, project, is_fresh(&q)).await?)
}

async fn project_fetch(State(desk): State<AppState>, Path(pid): Path<String>) -> ApiResult {
    let cfg = desk.config();
    let project = require_work_project(&cfg, &pid)?;
    let results = desk.git.fetch_repos(repo_refs(project)).await;
    desk.bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Git, project: Some(project.id.clone()) });
    ok_json(results)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects", get(projects))
        .route("/api/p/{pid}/status", get(project_status))
        .route("/api/p/{pid}/tasks", get(project_tasks))
        .route("/api/p/{pid}/tasks/sync", post(project_tasks_sync))
        .route("/api/p/{pid}/task", get(project_task))
        .route("/api/p/{pid}/task/note", post(project_task_note))
        .route("/api/p/{pid}/repos", get(project_repos))
        .route("/api/p/{pid}/git/fetch", post(project_fetch))
        .route("/api/projects/{pid}/mcp", get(crate::project_mcp::ops::route_list))
        .route("/api/projects/{pid}/mcp/servers", post(crate::project_mcp::ops::route_put))
        .route("/api/projects/{pid}/mcp/servers/{name}", delete(crate::project_mcp::ops::route_delete))
        .route("/api/projects/{pid}/mcp/pending/{id}", post(crate::project_mcp::ops::route_decide))
        .route("/api/projects/{pid}/mcp/readonly", post(crate::project_mcp::ops::route_readonly))
        .route("/api/projects/{pid}/mcp/env", post(crate::project_mcp::ops::route_env))
        .route("/api/projects/{pid}/mcp/probe", post(crate::project_mcp::ops::route_probe))
        .route("/api/projects/{pid}/mcp/import", post(crate::project_mcp::ops::route_import))
        .route("/api/projects/{pid}/skills", get(crate::project_skills::route_list).post(crate::project_skills::route_add))
        .route("/api/projects/{pid}/skills/{name}", delete(crate::project_skills::route_delete))
        .route("/api/projects/{pid}/skills/pending/{id}", post(crate::project_skills::route_decide))
        .route("/api/security/scanner", get(crate::project_mcp::ops::route_scanner))
        .route("/api/security/scanner/install", post(crate::project_mcp::ops::route_scanner_install))
}
