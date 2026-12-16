//! Операции своей доски: задачи, фазы, очередь (зависимости и `maxParallel`), слияние, файлы.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde_json::{json, Value};

use crate::task_progress::TaskProgress;
use crate::model_router::Decision;
use crate::claude_api::OutgoingMessage;
use crate::config::GitPolicy;
use crate::types::{AgtxTask, BoardState};
use crate::Desk;

use super::session::{self, alive, changed};
use super::store::{self, BoardFile, HistoryEntry, Priority, Task};
use super::{gitops, project_ctx, ProjectCtx};

mod agent;
mod launch;
mod merge;
mod transitions;
mod view;

pub use agent::{mirror_owner, owner_picked_model, prepare_start, read_output, send_to_task, sweep};
pub use launch::{
    continue_phase, ensure_task_session, freeze_task, next_queued, recover, restart_text, resume_after_restart, schedule, set_priority, take_task, RECOVER_PHASE,
    RESTART_PERMIT_REASON, RESTART_PHASE, RESTART_REASON,
};
pub use merge::{diff, open_pr};
pub use transitions::{auto_advance, auto_on, cancel_task, delete_task, move_task, reset_task_chat};
pub use view::{board_json, board_state, progress, set_settings, to_agtx};

pub(super) use merge::auto_merge;
pub(super) use transitions::{back_to, stop_auto};

use launch::{launch_phase, reserve_phase};
use merge::{close_out, finish};

/// Файлов за раз и размер файла при передаче между сессиями.
/// Файлов за раз у `create_task` и `send_to_task` — как у сообщения чата.
const MAX_FILES: usize = crate::uploads::MAX_MESSAGE_FILES;
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

pub fn ctx(desk: &Desk, pid: &str) -> anyhow::Result<ProjectCtx> {
    project_ctx(&desk.config(), pid).ok_or_else(|| anyhow!("{}", super::no_board_reason(&desk.config(), pid)))
}

#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub title: String,
    pub description: String,
    /// Файлы, которые копируются задаче (пути в папках проекта, вложений или файлов проекта).
    pub files: Vec<String>,
    /// Уже сохранённые файлы задачи (вложения формы): берутся как есть.
    pub saved: Vec<String>,
    pub deps: Vec<String>,
    pub repo: Option<String>,
    pub model: Option<String>,
    /// Уровень рассуждения агента (`low`…`max`); `None` — `board.effort`.
    pub effort: Option<String>,
    pub source: String,
    pub redmine: Option<i64>,
    pub peers: Vec<String>,
    pub priority: Priority,
    /// Критерии готовности («готово, когда…»), по желанию.
    pub acceptance: String,
    /// Бюджет, $ (`None` — по настройке проекта `budget.defaultTask`) и размер S/M/L (`budget.rs`).
    pub budget: Option<f64>,
    pub size: Option<String>,
    /// Поля задачи сборки владельца ([`crate::ext::TaskExt`]).
    pub ext: crate::ext::TaskExt,
    /// MCP задачи (`mcp_pick.rs`): имена, `auto` или `all`.
    pub mcp: Vec<String>,
}

/// Завести задачу в Backlog.
pub async fn create_task(desk: &Arc<Desk>, pid: &str, n: NewTask) -> anyhow::Result<Task> {
    let ctx = ctx(desk, pid)?;
    let title = n.title.trim().to_string();
    if title.is_empty() {
        bail!("Нужен заголовок");
    }
    // «[ЗАМОРОЖЕНО] …» в заголовке — сразу настоящая заморозка.
    let (title, frozen) = match store::strip_frozen_prefix(&title) {
        Some(clean) => (clean, true),
        None => (title, false),
    };
    let repo = match n.repo.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => Some(ctx.repo(r).ok_or_else(|| anyhow!("Нет репозитория {r} у проекта; есть: {}", repo_names(&ctx)))?.clone()),
        None => None,
    };
    let board = desk.board.get(pid);
    for d in &n.deps {
        if board.task(d).is_none() {
            bail!("Зависимость {d}: такой задачи нет на доске");
        }
    }
    let id = loop {
        let id = store::new_id();
        if board.task(&id).is_none() {
            break id;
        }
    };
    let mut attachments = n.saved.clone();
    if !n.files.is_empty() {
        attachments.extend(copy_files(desk, &ctx, &n.files, &task_files_dir(desk, pid, &id))?);
    }
    let now = store::now();
    let sched = super::schedule::TaskSched::initial(n.size.as_deref(), &title, &n.description);
    let task = Task {
        id: id.clone(),
        title,
        description: n.description.trim().to_string(),
        acceptance: n.acceptance.trim().to_string(),
        mcp: n.mcp.clone(),
        attachments,
        status: "backlog".into(),
        deps: n.deps.clone(),
        repo: repo.as_ref().map(|(_, p)| p.clone()),
        repo_name: repo.as_ref().map(|(n, _)| n.clone()),
        redmine: n.redmine,
        created_at: now.clone(),
        updated_at: now.clone(),
        source: if n.source.is_empty() { "owner".into() } else { n.source.clone() },
        priority: n.priority,
        frozen,
        sched,
        budget: n.budget.or_else(|| super::budget::get_cfg(desk, pid).default_task),
        size: n.size.clone(),
        effort: n.effort.clone(),
        ext: n.ext.clone(),
        // Новая задача — в конец своего уровня.
        order: board.tasks.iter().filter(|t| t.priority == n.priority).map(|t| t.order).max().unwrap_or(0) + 10,
        history: vec![HistoryEntry { at: now, kind: "create".into(), text: format!("заведена ({})", if n.source.is_empty() { "owner" } else { &n.source }) }],
        ..Task::default()
    };
    let task = desk.board.update(pid, |b| {
        let mut task = task;
        task.number = b.next_number();
        b.tasks.push(task.clone());
        for p in &n.peers {
            b.grants.push(store::Grant { a: id.clone(), b: p.clone(), mode: "message".into() });
        }
        task
    })?;
    if let Some(m) = n.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        desk.task_models.set_task(pid, &id, Some(m))?;
    }
    changed(desk, pid);
    // Размер не задан — решатель уточняет оценку по словам (подсказка, в фоне).
    super::schedule::spawn_size_hint(desk, pid, &task);
    // Разговор по задаче Redmine до доски — начало чата её агента, второго чата у задачи нет.
    super::session::adopt_redmine_chats(desk, pid, &task.id);
    crate::ext::task_created(desk, pid, &task);
    tokio::spawn(sweep(desk.clone(), pid.to_string()));
    Ok(task)
}

fn repo_names(ctx: &ProjectCtx) -> String {
    ctx.repos.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
}

pub fn task_files_dir(desk: &Desk, pid: &str, id: &str) -> PathBuf {
    crate::uploads::uploads_dir(&desk.paths.data_dir, pid).join("board").join(id)
}

/// Корни, откуда сессии доски могут передавать файлы.
/// Worktree задач лежат в `DATA_DIR/worktrees/<проект>/` (прежние — в репозиториях, `.slvs/worktrees/`),
/// скриншоты агенты пишут и в `/tmp`.
pub fn file_roots(desk: &Desk, ctx: &ProjectCtx) -> Vec<PathBuf> {
    let wts = desk.paths.data_dir.join("worktrees").join(crate::uploads::safe_segment(&ctx.id));
    let mut roots = vec![crate::uploads::uploads_dir(&desk.paths.data_dir, &ctx.id), desk.board.files_dir(&ctx.id), wts];
    roots.extend(ctx.dirs.iter().map(PathBuf::from));
    roots.extend(ctx.repos.iter().map(|(_, p)| PathBuf::from(p)));
    roots.extend(crate::shared_files::temp_roots());
    roots.into_iter().filter_map(|r| std::fs::canonicalize(&r).ok()).collect()
}

/// Скопировать файлы в папку получателя; пути — только из папок проекта, вложений и файлов проекта.
pub fn copy_files(desk: &Desk, ctx: &ProjectCtx, paths: &[String], dest: &Path) -> anyhow::Result<Vec<String>> {
    if paths.is_empty() {
        return Ok(vec![]);
    }
    if paths.len() > MAX_FILES {
        bail!("Не больше {MAX_FILES} файлов за раз");
    }
    let roots = file_roots(desk, ctx);
    let mut checked = Vec::new();
    for p in paths {
        let src = std::fs::canonicalize(p.trim()).map_err(|e| anyhow!("Файл {p}: {e}"))?;
        if !roots.iter().any(|r| src.starts_with(r)) {
            bail!("Файл {p} вне папок проекта, вложений, файлов проекта и /tmp");
        }
        let meta = std::fs::metadata(&src)?;
        if !meta.is_file() {
            bail!("{p} — не файл");
        }
        if meta.len() > MAX_FILE_BYTES {
            bail!("Файл {p} больше 50 МБ");
        }
        checked.push(src);
    }
    std::fs::create_dir_all(dest)?;
    let canon_dest = std::fs::canonicalize(dest)?;
    let mut out = Vec::new();
    for src in checked {
        if src.parent() == Some(canon_dest.as_path()) {
            out.push(src.to_string_lossy().into_owned());
            continue; // уже у получателя
        }
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let mut target = canon_dest.join(&name);
        let mut n = 1;
        while target.exists() {
            n += 1;
            target = canon_dest.join(format!("{n}-{name}"));
        }
        std::fs::copy(&src, &target)?;
        out.push(target.to_string_lossy().into_owned());
    }
    Ok(out)
}
