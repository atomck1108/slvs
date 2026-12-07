//! Статус источников, события (SSE), лимиты, замки доски.

use std::collections::HashMap;
use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::Router;
use futures::{Stream, StreamExt};
use serde_json::json;
use tokio_stream::wrappers::BroadcastStream;

use crate::cliproxy::cliproxy_target;
use crate::desk::Desk;
use crate::harness::harness_status;
use crate::types::*;

use super::{is_fresh, ok_json, ApiResult, AppState};

/// `claude` в PATH или в ~/.local/bin.
fn find_claude(desk: &Desk) -> Option<String> {
    let home = desk.env.home();
    let mut dirs: Vec<std::path::PathBuf> = vec![home.join(".local").join("bin"), home.join(".claude").join("local")];
    if let Some(path) = desk.env.var("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter().map(|d| d.join("claude")).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

async fn status(State(desk): State<AppState>) -> ApiResult {
    let user = desk.redmine.current_user().await;
    let redmine = desk.redmine.settings().await;
    let repos = desk.git.list_repo_names().unwrap_or_default();
    let harness = harness_status(desk.config().harness_path.as_deref(), &desk.env.home());
    let configured = desk.config().claude.executable.clone();
    let executable = configured.clone().or_else(|| find_claude(&desk)).unwrap_or_else(|| "встроенный в SDK".into());
    let binary_ok = configured.as_ref().is_none_or(|p| std::path::Path::new(p).exists());
    let (mut base_url, mut proxy_error, mut proxy_up) = (String::new(), String::new(), false);
    match cliproxy_target(&*desk.env) {
        Ok(t) => {
            base_url = t.base_url;
            proxy_up = desk.http.get(&base_url).timeout(Duration::from_millis(1500)).send().await.is_ok();
        }
        Err(e) => proxy_error = format!("{e:#}"),
    }
    let claude_message = if !binary_ok {
        format!("Не найден {}", configured.unwrap_or_default())
    } else if !proxy_error.is_empty() {
        proxy_error
    } else if proxy_up {
        format!("Claude Code через CLIProxy {base_url}")
    } else {
        format!("CLIProxy не отвечает на {base_url}")
    };
    let c = &desk.config();
    let vault_ok = desk.obsidian.exists();
    let bothub = crate::projects::bothub_configured(&desk).await;
    ok_json(AppStatus {
        redmine: match user {
            Ok((_, name)) => RedmineSourceStatus {
                ok: true,
                message: match &redmine.key_source {
                    Some(src) => format!("Вошли как {name} (ключ: {src})"),
                    None => format!("Вошли как {name}"),
                },
                user: Some(name),
                url: redmine.url.clone(),
                off: false,
            },
            // Redmine ни у одного проекта или ключ не задан — «не подключено», а не ошибка.
            Err(_) if desk.config().redmine_project().is_none() => {
                RedmineSourceStatus { ok: false, message: "Redmine не подключён (настройки проекта)".into(), user: None, url: redmine.url.clone(), off: true }
            }
            Err(_) if redmine.key.is_none() => RedmineSourceStatus {
                ok: false,
                message: "Ключ Redmine не задан — его можно задать в настройках проекта".into(),
                user: None,
                url: redmine.url.clone(),
                off: true,
            },
            Err(e) => RedmineSourceStatus { ok: false, message: format!("{e:#}"), user: None, url: redmine.url.clone(), off: false },
        },
        obsidian: ObsidianSourceStatus {
            ok: vault_ok,
            message: if vault_ok { format!("Волт «{}»", desk.obsidian.vault_name) } else { format!("Нет папки {}", c.vault_path) },
            vault: desk.obsidian.vault_name.clone(),
            path: c.vault_path.clone(),
        },
        git: GitSourceStatus {
            ok: !repos.is_empty(),
            message: if repos.is_empty() { format!("Нет репозиториев в {}", c.repos_root) } else { format!("{} репозиториев", repos.len()) },
            root: c.repos_root.clone(),
            repos: repos.len(),
        },
        claude: ClaudeSourceStatus {
            ok: binary_ok && proxy_up,
            message: claude_message,
            executable,
            cwd: c.claude.cwd.clone(),
            additional_directories: c.claude.additional_directories.clone(),
        },
        harness,
        bothub,
        version: crate::VERSION.to_string(),
    })
}

pub(super) fn keep_alive() -> KeepAlive {
    KeepAlive::new().interval(Duration::from_secs(20)).event(Event::default().event("ping").data(""))
}

async fn events(State(desk): State<AppState>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = BroadcastStream::new(desk.bus.subscribe()).filter_map(|e| async move {
        let e = e.ok()?;
        Some(Ok(Event::default().data(serde_json::to_string(&e).ok()?)))
    });
    Sse::new(stream).keep_alive(keep_alive())
}

async fn limits(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let info = desk.limits.get(desk.env.clone(), is_fresh(&q)).await?;
    let stop = desk.claude_stop.snapshot().await;
    ok_json(desk.limits.with_last_known(info, &stop))
}

/// `GET /api/diag/board-locks` — взятые сейчас замки доски (ключ, место в коде, сколько держатся).
async fn board_locks(State(desk): State<AppState>) -> ApiResult {
    ok_json(json!({ "locks": desk.board.held_locks() }))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/events", get(events))
        .route("/api/limits", get(limits))
        .route("/api/diag/board-locks", get(board_locks))
        .route("/api/web/status", get(crate::web_mcp::status_route))
        .route("/mcp/web", post(crate::web_mcp::route).get(crate::web_mcp::route_get))
}
