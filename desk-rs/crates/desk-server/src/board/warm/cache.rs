use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::fsutil::{dir_size, mtime};
use super::plan::repo_cache;
use super::settings::settings;
use super::target::{drop_target, SEEDED};

/// Worktree задачи и имя её репозитория; `None` — у задачи нет worktree или репозитория.
fn worktree_and_repo(t: &super::store::Task) -> Option<(String, String)> {
    let (wt, repo) = (t.worktree.clone()?, t.repo.as_ref()?);
    Some((wt, t.repo_name.clone().unwrap_or_else(|| super::dir_name(repo))))
}

/// Задача закрыта, её worktree убран: кэш сборки — в базу и под предел (в фоне).
pub fn on_task_closed(desk: &crate::Desk, pid: &str, t: &super::store::Task) {
    let Some((wt, repo_name)) = worktree_and_repo(t) else { return };
    let mut keep = cache_keep(desk);
    if let Some(n) = Path::new(&wt).file_name() {
        let key = (crate::uploads::safe_segment(pid), n.to_string_lossy().into_owned());
        keep.active.remove(&key);
        keep.known.remove(&key);
    }
    let global_max = crate::disk::DiskSettings::load(&desk.paths.data_dir).cache_max_bytes();
    let (data, pid) = (desk.paths.data_dir.clone(), pid.to_string());
    tokio::task::spawn_blocking(move || {
        on_worktree_removed(&data, &pid, &repo_name, Path::new(&wt), &keep);
        let r = enforce_cache_cap(&data.join("cache"), None, global_max, &keep);
        r.log("потолок кэша сборок");
    });
}

/// Задачу остановили (отмена): копия её target убирается сразу, без переноса в базу.
/// Пометка «подготовка выполнена» остаётся; запущенный снова агент получит target засеянным заново.
pub fn on_task_cancelled(desk: &crate::Desk, pid: &str, t: &super::store::Task) {
    let Some((wt, repo_name)) = worktree_and_repo(t) else { return };
    let Some(name) = Path::new(&wt).file_name().map(|n| n.to_os_string()) else { return };
    let target = repo_cache(&desk.paths.data_dir, pid, &repo_name).join("tasks").join(name).join("target");
    tokio::task::spawn_blocking(move || drop_target(&target));
}

/// worktree задачи убран: target задачи становится базой репозитория, кэш проекта — не больше предела.
pub fn on_worktree_removed(data_dir: &Path, pid: &str, repo_name: &str, wt: &Path, keep: &CacheKeep) {
    let s = settings(data_dir, pid);
    let cache = repo_cache(data_dir, pid, repo_name);
    let Some(name) = wt.file_name() else { return };
    let task_dir = cache.join("tasks").join(name);
    let target = task_dir.join("target");
    if target.join("debug").is_dir() {
        let base = cache.join("base");
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(target.join("debug").join("incremental"));
        let _ = std::fs::remove_file(target.join(SEEDED));
        if let Err(e) = std::fs::rename(&target, &base) {
            tracing::warn!("кэш сборки: {} → база: {e}", target.display());
        }
    }
    let _ = std::fs::remove_dir_all(&task_dir);
    let r = enforce_cache_cap(&data_dir.join("cache"), Some(pid), s.cache_max_bytes, keep);
    r.log("предел кэша проекта");
}

/// Что из кэша сборок не трогать. Ключ — (папка проекта в кэше, имя worktree задачи).
#[derive(Debug, Clone, Default)]
pub struct CacheKeep {
    /// Задачи в Running/Review и с идущим ходом агента — их копии не удаляются никогда.
    pub active: std::collections::HashSet<(String, String)>,
    /// Прочие задачи с worktree (Backlog/Planning/Done): копии уходят после сирот.
    pub known: std::collections::HashSet<(String, String)>,
    /// Папки проектов, которые есть в панели: их базы не удаляются.
    pub projects: std::collections::HashSet<String>,
}

/// Состояние задач всех проектов для потолка кэша.
pub fn cache_keep(desk: &crate::Desk) -> CacheKeep {
    use crate::claude_api::SessionStatus;
    let mut k = CacheKeep::default();
    for pid in desk.config().project_ids() {
        let seg = crate::uploads::safe_segment(&pid);
        for t in &desk.board.get(&pid).tasks {
            let Some(name) = t.worktree.as_deref().and_then(|w| Path::new(w).file_name()).map(|n| n.to_string_lossy().into_owned()) else { continue };
            let busy = t
                .session_id
                .as_deref()
                .and_then(|s| desk.claude().session(s))
                .is_some_and(|s| matches!(s.status, SessionStatus::Starting | SessionStatus::Running | SessionStatus::Waiting));
            if busy || matches!(t.status.as_str(), "running" | "review") {
                k.active.insert((seg.clone(), name));
            } else {
                k.known.insert((seg.clone(), name));
            }
        }
        k.projects.insert(seg);
    }
    k
}

/// Итог потолка: сколько было и стало, что убрано.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapReport {
    pub before: u64,
    pub after: u64,
    pub removed: Vec<String>,
    /// Потолок недостижим: всё оставшееся — активные задачи и базы.
    pub over: bool,
}

impl CapReport {
    pub fn freed(&self) -> u64 {
        self.before.saturating_sub(self.after)
    }

    pub fn log(&self, what: &str) {
        if !self.removed.is_empty() {
            tracing::info!("кэш сборки ({what}): убрано {} МБ — {}", self.freed() >> 20, self.removed.join(", "));
        }
    }
}

/// Давность копии: последняя сборка меняет `target/debug` и `deps`, а не саму папку задачи.
fn copy_mtime(p: &Path) -> SystemTime {
    ["target", "target/debug", "target/debug/deps", "target/debug/.fingerprint"].iter().map(|x| mtime(&p.join(x))).fold(mtime(p), SystemTime::max)
}

/// Кэш сборок (`DATA_DIR/cache`, или только проект `only`) — не больше `max` байт. Уходят по очереди:
/// копии задач, которых нет на досках, и базы удалённых проектов; затем копии задач не в Running/Review
/// (старые первыми). Копии активных задач и базы проектов панели не трогаются никогда — если остались
/// только они, `over`. `max = 0` — убрать всё, что можно («Очистить сейчас», мало места).
pub fn enforce_cache_cap(cache_root: &Path, only: Option<&str>, max: u64, keep: &CacheKeep) -> CapReport {
    let only = only.map(crate::uploads::safe_segment);
    let mut candidates: Vec<(u8, SystemTime, PathBuf)> = Vec::new();
    let mut total = 0;
    for proj in std::fs::read_dir(cache_root).into_iter().flatten().flatten() {
        let seg = proj.file_name().to_string_lossy().into_owned();
        if only.as_ref().is_some_and(|o| *o != seg) || !proj.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        total += dir_size(&proj.path());
        let known_project = keep.projects.contains(&seg);
        for repo in std::fs::read_dir(proj.path()).into_iter().flatten().flatten() {
            for t in std::fs::read_dir(repo.path().join("tasks")).into_iter().flatten().flatten() {
                let key = (seg.clone(), t.file_name().to_string_lossy().into_owned());
                if keep.active.contains(&key) {
                    continue;
                }
                candidates.push((u8::from(keep.known.contains(&key)), copy_mtime(&t.path()), t.path()));
            }
            let base = repo.path().join("base");
            if base.exists() && !known_project {
                candidates.push((0, mtime(&base), base));
            }
        }
    }
    candidates.sort();
    let mut r = CapReport { before: total, ..Default::default() };
    for (_, _, p) in candidates {
        if total <= max {
            break;
        }
        let size = dir_size(&p);
        if std::fs::remove_dir_all(&p).is_ok() {
            total = total.saturating_sub(size);
            r.removed.push(format!("{} ({} МБ)", p.strip_prefix(cache_root).unwrap_or(&p).display(), size >> 20));
        }
    }
    r.after = total;
    r.over = total > max && max > 0;
    r
}
