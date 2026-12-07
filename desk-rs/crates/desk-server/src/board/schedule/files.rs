use super::*;

// ---------- файлы репозиториев (кэш) ----------

type FilesCache = Mutex<HashMap<String, (Instant, Arc<Vec<String>>)>>;

fn files_cache() -> &'static FilesCache {
    static C: OnceLock<FilesCache> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Снимок списков файлов (что уже в кэше).
pub(super) fn files_snapshot() -> HashMap<String, Arc<Vec<String>>> {
    files_cache().lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, (_, v))| (k.clone(), v.clone())).collect()
}

async fn refresh_files(repo: &str) {
    let fresh = files_cache().lock().unwrap_or_else(|e| e.into_inner()).get(repo).is_some_and(|(at, _)| at.elapsed() < FILES_TTL);
    if fresh {
        return;
    }
    if let Ok(out) = gitops::git(Path::new(repo), &["ls-files"]).await {
        let list: Vec<String> = out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
        files_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(repo.to_string(), (Instant::now(), Arc::new(list)));
    }
}

/// Что ветка задачи уже поменяла: дифф против базы и незакоммиченное.
async fn diff_files(wt: &Path, base: &str) -> Vec<String> {
    let mut out: Vec<String> = gitops::git(wt, &["diff", "--name-only", &format!("{base}...HEAD")]).await.unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    for l in gitops::dirty(wt).await {
        // `XY путь` или `XY старый -> новый`.
        let p = l.get(2..).unwrap_or("").trim();
        let p = p.rsplit(" -> ").next().unwrap_or(p).trim_matches('"').to_string();
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out.truncate(500);
    out
}

/// Перед решением очереди (без замка проекта): списки файлов репозиториев и дифф идущих задач.
pub async fn prepare(desk: &Desk, pid: &str) {
    if !SchedConfig::for_project(desk, pid).avoid_overlap {
        return;
    }
    let Some(ctx) = super::project_ctx(&desk.config(), pid) else { return };
    for (_, r) in &ctx.repos {
        refresh_files(r).await;
    }
    let b = desk.board.get(pid);
    for t in b.tasks.iter().filter(|t| matches!(t.status.as_str(), "running" | "review") && is_started(t)) {
        let (Some(wt), Some(base)) = (&t.worktree, &t.base_branch) else { continue };
        if !Path::new(wt).exists() {
            continue;
        }
        let files = diff_files(Path::new(wt), base).await;
        if files != t.sched.touched {
            let _ = desk.board.update_task(pid, &t.id, |t| t.sched.touched = files);
        }
    }
}
