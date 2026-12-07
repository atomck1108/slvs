//! Задачи проекта из локального хранилища: страница задач и доска читают только его.
//!
//! * Доска своего движка — из памяти (`board/`), с тем же прогрессом, что на доске
//!   ([`crate::board::engine::progress`]), и номером `#N`.
//! * GitHub (issues, PR) — копия в `DATA_DIR/projects/<проект>/external.json`. Её подтягивает
//!   фоновая синхронизация: при старте, раз в [`SYNC_EVERY`], по «Обновить» (`?fresh=1` или
//!   `POST /api/p/:pid/tasks/sync`); время и ошибка последней синхронизации — в ответе.
//! * Ветки (git) — последний снимок; страница сама git не ждёт: ответ собирается из кэша, а
//!   пересборка со свежим git идёт в фоне и шлёт `tasks-changed`.
//!
//! Запрос страницы не ходит в сеть и не ждёт git: при первом открытии — доска, заметки, баги и
//! копия GitHub без веток, ветки догружаются фоном.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::WorkProject;
use crate::desk::Desk;
use crate::types::{BranchState, ChangeSource, DeskEvent, GithubIssue, GithubPr, WorkTask};
use crate::work_tasks::{self, WorkTasksResponse};

/// Как часто подтягивать GitHub в локальную копию.
pub const SYNC_EVERY: Duration = Duration::from_secs(5 * 60);
/// Через сколько кэш страницы пересобирается фоном (со свежим git).
pub const REBUILD_AFTER: Duration = Duration::from_secs(60);

/// Локальная копия GitHub проекта.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct External {
    pub issues: Vec<GithubIssue>,
    pub prs: Vec<GithubPr>,
    /// Когда синхронизация последний раз удалась (RFC 3339).
    pub synced_at: Option<String>,
    /// Ошибка последней попытки (данные — от прошлой удачной).
    pub error: Option<String>,
}

pub fn external_path(data_dir: &Path, pid: &str) -> PathBuf {
    let safe: String = pid.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    data_dir.join("projects").join(safe).join("external.json")
}

pub fn load_external(data_dir: &Path, pid: &str) -> External {
    std::fs::read_to_string(external_path(data_dir, pid)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_external(data_dir: &Path, pid: &str, e: &External) -> anyhow::Result<()> {
    crate::util::write_json_pretty(&external_path(data_dir, pid), e)
}

/// Копия GitHub из памяти: файл перечитывается, только когда поменялся (по времени и размеру).
pub fn external_cached(sync: &WorkSync, data_dir: &Path, pid: &str) -> External {
    let path = external_path(data_dir, pid);
    let stamp = std::fs::metadata(&path).ok().map(|m| (m.modified().ok(), m.len()));
    let mut g = sync.ext.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, e)) = g.get(pid) {
        if *s == stamp {
            return e.clone();
        }
    }
    let e = load_external(data_dir, pid);
    g.insert(pid.to_string(), (stamp, e.clone()));
    e
}

type Stamp = Option<(Option<std::time::SystemTime>, u64)>;

/// Кэш страниц задач, идущие пересборки и локальные факты задач своей доски (ветки из последнего
/// снимка git, транскрипты агентов на диске) — из них считает прогресс `board::engine::progress`.
pub struct WorkSync {
    pages: Mutex<HashMap<String, (WorkTasksResponse, Instant)>>,
    running: Mutex<HashSet<String>>,
    ext: Mutex<HashMap<String, (Stamp, External)>>,
    /// Проект → задача доски → её ветки (последний снимок git, обновляется фоном).
    facts: Mutex<HashMap<String, HashMap<String, Vec<BranchState>>>>,
    /// Транскрипты агентов на диске (`~/.claude/projects/<worktree>/…`): задачи без ленты сессии
    /// панели — пришедшие из agtx и после перезапуска панели.
    pub disk: Arc<crate::task_progress::ProgressTracker>,
}

impl WorkSync {
    pub fn new(claude_dir: PathBuf) -> WorkSync {
        WorkSync {
            pages: Mutex::default(),
            running: Mutex::default(),
            ext: Mutex::default(),
            facts: Mutex::default(),
            disk: Arc::new(crate::task_progress::ProgressTracker::new(claude_dir)),
        }
    }
    /// Ветки задач доски проекта из последнего снимка git.
    pub fn facts(&self, pid: &str) -> HashMap<String, Vec<BranchState>> {
        self.facts.lock().unwrap_or_else(|e| e.into_inner()).get(pid).cloned().unwrap_or_default()
    }
    pub fn set_facts(&self, pid: &str, f: HashMap<String, Vec<BranchState>>) {
        self.facts.lock().unwrap_or_else(|e| e.into_inner()).insert(pid.to_string(), f);
    }
    fn cached(&self, pid: &str) -> Option<(WorkTasksResponse, Instant)> {
        self.pages.lock().unwrap_or_else(|e| e.into_inner()).get(pid).cloned()
    }
    fn store(&self, pid: &str, r: WorkTasksResponse) {
        self.pages.lock().unwrap_or_else(|e| e.into_inner()).insert(pid.to_string(), (r, Instant::now()));
    }
    /// Пересборка проекта уже идёт — вторую не начинать.
    fn begin(&self, key: &str) -> bool {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).insert(key.to_string())
    }
    fn end(&self, key: &str) {
        self.running.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    }
}

/// Подтянуть GitHub проекта в локальную копию. Ошибка — в копии, данные — прежние.
pub async fn sync_github(desk: &Desk, project: &WorkProject) -> External {
    let mut ext = load_external(&desk.paths.data_dir, &project.id);
    let Some(repo) = &project.github else { return ext };
    let (issues, prs) = tokio::join!(desk.github.list_issues(repo, true), desk.github.list_prs(repo, true));
    let mut errors = Vec::new();
    match issues {
        Ok(v) => ext.issues = v,
        Err(e) => errors.push(format!("issues: {e:#}")),
    }
    match prs {
        Ok(v) => ext.prs = v,
        Err(e) => errors.push(format!("PR: {e:#}")),
    }
    if errors.is_empty() {
        ext.synced_at = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        ext.error = None;
    } else {
        ext.error = Some(errors.join("; "));
        tracing::warn!("GitHub {}: {}", project.id, errors.join("; "));
    }
    if let Err(e) = save_external(&desk.paths.data_dir, &project.id, &ext) {
        tracing::warn!("GitHub {}: копия не сохранилась: {e:#}", project.id);
    }
    ext
}

/// Пересобрать страницу задач (свежий git, при `pull` — и GitHub) и сказать фронту.
pub async fn rebuild(desk: &Arc<Desk>, project: &WorkProject, pull: bool) {
    if !desk.work_sync.begin(&project.id) {
        return;
    }
    let started = Instant::now();
    if pull && project.github.is_some() {
        sync_github(desk, project).await;
        if crate::board::native(&desk.config(), &project.id) {
            crate::board::migrate::close_merged(desk, &project.id).await;
        }
    }
    match work_tasks::get_work_tasks(desk, project, true).await {
        Ok(r) => {
            let changed = desk.work_sync.cached(&project.id).is_none_or(|(old, _)| old.tasks != r.tasks || old.errors != r.errors);
            desk.work_sync.store(&project.id, r);
            if changed {
                desk.bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Git, project: Some(project.id.clone()) });
            }
        }
        Err(e) => tracing::warn!("задачи {}: пересборка: {e:#}", project.id),
    }
    tracing::debug!(target: "desk_server::timing", "задачи {}: пересборка {} мс (GitHub: {pull})", project.id, started.elapsed().as_millis());
    desk.work_sync.end(&project.id);
}

/// Страница задач: из кэша (или быстрая сборка без git), с живой доской поверх. Не ждёт сети и
/// git; устаревшее пересобирается фоном.
pub async fn page(desk: &Arc<Desk>, project: &WorkProject, fresh: bool) -> anyhow::Result<WorkTasksResponse> {
    let cached = desk.work_sync.cached(&project.id);
    let mut resp = match &cached {
        Some((r, _)) => r.clone(),
        None => work_tasks::quick_work_tasks(desk, project).await?,
    };
    work_tasks::overlay_board(desk, project, &mut resp).await;
    let ext = load_external(&desk.paths.data_dir, &project.id);
    if let Some(e) = &ext.error {
        resp.errors.push(format!("GitHub: {e} (показана копия{})", ext.synced_at.as_deref().map(|t| format!(" от {t}")).unwrap_or_default()));
    }
    resp.github_synced_at = ext.synced_at.clone();
    let stale = cached.as_ref().is_none_or(|(_, at)| at.elapsed() > REBUILD_AFTER);
    let never_synced = project.github.is_some() && ext.synced_at.is_none() && ext.error.is_none();
    if fresh || stale || never_synced {
        let (desk, project) = (desk.clone(), project.clone());
        tokio::spawn(async move { rebuild(&desk, &project, fresh || never_synced).await });
    }
    Ok(resp)
}

/// Фоновая синхронизация GitHub всех проектов: при старте и раз в [`SYNC_EVERY`].
pub fn spawn(desk: &Arc<Desk>) -> tokio::task::JoinHandle<()> {
    let desk = desk.clone();
    tokio::spawn(async move {
        loop {
            for p in desk.config().projects.clone() {
                // GitHub — в копию; у своей доски ещё и ветки задач для прогресса (git локальный).
                if p.github.is_some() || crate::board::native(&desk.config(), &p.id) {
                    rebuild(&desk, &p, p.github.is_some()).await;
                }
            }
            tokio::time::sleep(SYNC_EVERY).await;
        }
    })
}

/// Задачи проекта в ответе — те же объекты, что и на доске (для тестов и сверки).
pub fn board_task<'a>(r: &'a WorkTasksResponse, id: &str) -> Option<&'a WorkTask> {
    r.tasks.iter().find(|t| t.key == work_tasks::board_key(id))
}

/// Прогресс задач своей доски по транскриптам агентов на диске: раз в 10 с. Нужен задачам, у
/// которых нет ленты сессии панели (пришли из agtx, панель перезапущена): иначе у них осталась бы
/// только шкала «по фазе». Видимые изменения — событием доски и страницы задач.
pub fn spawn_disk_progress(desk: &Arc<Desk>) -> tokio::task::JoinHandle<()> {
    let desk = desk.clone();
    tokio::spawn(async move {
        loop {
            let pids: Vec<String> = desk.config().projects.iter().map(|p| p.id.clone()).filter(|id| crate::board::native(&desk.config(), id)).collect();
            observe_disk(&desk, &pids);
            let tracker = desk.work_sync.disk.clone();
            if let Ok(changed) = tokio::task::spawn_blocking(move || tracker.refresh(chrono::Utc::now())).await {
                for pid in changed {
                    desk.bus.emit(DeskEvent::BoardChanged { project: pid.clone(), connected: true });
                    desk.bus.emit(DeskEvent::TasksChanged { source: ChangeSource::Board, project: Some(pid) });
                }
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    })
}

/// Снимок задач своей доски для чтения транскриптов (без ввода-вывода).
pub fn observe_disk(desk: &Desk, pids: &[String]) {
    for pid in pids {
        let b = desk.board.get(pid);
        let tasks: Vec<crate::types::AgtxTask> = b.tasks.iter().map(|t| crate::board::engine::to_agtx(&b, t)).collect();
        desk.work_sync.disk.observe(pid, &tasks);
    }
}
