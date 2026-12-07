use super::*;

pub fn repo_refs(project: &WorkProject) -> Vec<RepoRef> {
    list_repos(project.repos_root.as_deref(), &project.repos)
}

/// Источники задач рабочего проекта.
pub struct WorkSources {
    pub snapshots: Snapshots,
    pub agtx: Vec<AgtxTask>,
    pub issues: Vec<GithubIssue>,
    pub prs: Vec<GithubPr>,
    pub bugs: Vec<BugEntry>,
    pub notes: Vec<TaskNoteDetail>,
    pub errors: Vec<String>,
    /// Задачи — своей доски (`board.engine: native`), а не agtx.
    pub native: bool,
    /// Своя доска: id задачи → её прежний номер в agtx (заметки старой доски ссылаются на него).
    pub agtx_refs: std::collections::HashMap<String, String>,
}

/// Ключ задачи доски на странице задач (тот же у своей доски и agtx: на нём висят чаты).
pub fn board_key(id: &str) -> String {
    format!("agtx:{id}")
}

/// Источники задач. GitHub — из локальной копии (`work_sync.rs`), в сеть не ходит.
pub async fn load_sources(desk: &Desk, project: &WorkProject, fresh: bool) -> anyhow::Result<WorkSources> {
    load_sources_with(desk, project, fresh, true).await
}

/// `git: false` — без снимка репозиториев (быстрая сборка: ветки догрузятся фоном).
pub async fn load_sources_with(desk: &Desk, project: &WorkProject, fresh: bool, git: bool) -> anyhow::Result<WorkSources> {
    let mut errors = Vec::new();
    let snapshots_f = async {
        if git {
            desk.git.scan_repos(&project.id, repo_refs(project), fresh).await
        } else {
            Ok(Arc::new(Vec::new()))
        }
    };
    let native = crate::board::native(&desk.config(), &project.id);
    if native {
        // Старые задачи (баги, заметки) — на доску один раз; дальше их нет в списке.
        if let Err(e) = crate::board::migrate::import_legacy(desk, project) {
            errors.push(format!("Перенос багов и заметок на доску: {e:#}"));
        }
    }
    let board_f = async {
        if native {
            Some(crate::board::engine::board_state(desk, &project.id))
        } else {
            None
        }
    };
    let (snapshots, board) = tokio::join!(snapshots_f, board_f);
    let snapshots = snapshots?;
    let ext = crate::work_sync::load_external(&desk.paths.data_dir, &project.id);
    let (issues, prs) = if project.github.is_some() { (ext.issues, ext.prs) } else { Default::default() };
    let bugs = match project.bugs_file.as_ref().filter(|_| !native) {
        Some(f) => read_bugs(f).unwrap_or_else(|e| {
            errors.push(format!("Реестр багов: {e:#}"));
            vec![]
        }),
        None => vec![],
    };
    let notes = match &project.notes_dir {
        Some(d) => desk.obsidian.list_notes_in(d).unwrap_or_else(|e| {
            errors.push(format!("Заметки: {e:#}"));
            vec![]
        }),
        None => vec![],
    };
    if let Some(err) = board.as_ref().and_then(|b| b.error.as_deref()) {
        errors.push(format!("agtx: {err}"));
    }
    let agtx_refs = if native {
        desk.board.get(&project.id).tasks.iter().filter_map(|t| Some((t.id.clone(), t.agtx_ref.clone().filter(|r| !r.is_empty())?))).collect()
    } else {
        Default::default()
    };
    Ok(WorkSources { snapshots, agtx: board.map(|b| b.tasks).unwrap_or_default(), issues, prs, bugs, notes, errors, native, agtx_refs })
}
