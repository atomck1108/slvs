use super::*;

pub async fn build_task(project: &WorkProject, d: &Draft, snapshots: &Snapshots, sessions: usize) -> WorkTask {
    let (stage, label) = stage_of(d);
    let branches = branches_of(d, snapshots).await;
    let readiness = work_readiness(d, stage, &branches, project.github.is_some());
    WorkTask {
        key: d.key.clone(),
        project_id: project.id.clone(),
        source: d.source,
        title: match (&d.note, d.source) {
            (Some(n), WorkSource::Note) if !n.note.title.is_empty() => n.note.title.clone(),
            _ => d.title.clone(),
        },
        stage,
        status_label: label,
        updated: d
            .agtx
            .as_ref()
            .and_then(|a| a.updated_at.clone())
            .or_else(|| d.pr.as_ref().map(|p| p.updated_at.clone()))
            .or_else(|| d.issue.as_ref().map(|i| i.updated_at.clone()))
            .or_else(|| d.bug.as_ref().map(|b| b.date.clone()))
            .or_else(|| d.note.as_ref().and_then(|n| n.note.updated.clone())),
        url: d
            .pr
            .as_ref()
            .map(|p| p.url.clone())
            .or_else(|| d.issue.as_ref().map(|i| i.url.clone()))
            .or_else(|| d.agtx.as_ref().and_then(|a| a.pr_url.clone())),
        issue: d.issue.clone(),
        pr: d.pr.clone(),
        agtx: d.agtx.clone(),
        bug: d.bug.clone(),
        note: d.note.as_ref().map(|n| n.note.clone()),
        branches,
        readiness,
        sessions,
        board: None,
    }
}

/// Быстрая страница: доска, заметки, баги и копия GitHub без снимка git.
pub async fn quick_work_tasks(desk: &Desk, project: &WorkProject) -> anyhow::Result<WorkTasksResponse> {
    let src = load_sources_with(desk, project, false, false).await?;
    let tasks = sorted_tasks(desk, project, &src).await;
    Ok(WorkTasksResponse { tasks, errors: src.errors, github_synced_at: None })
}

/// Задачи страницы из источников, отсортированные по [`compare`].
async fn sorted_tasks(desk: &Desk, project: &WorkProject, src: &WorkSources) -> Vec<WorkTask> {
    let backend = desk.claude();
    let drafts = draft_tasks(src, now_millis());
    let mut tasks = futures::future::join_all(
        drafts.iter().map(|d| build_task(project, d, &src.snapshots, backend.stored_session_count(&project.id, &d.key))),
    )
    .await;
    tasks.sort_by(compare);
    tasks
}

pub fn compare(a: &WorkTask, b: &WorkTask) -> std::cmp::Ordering {
    stage_rank(a.stage)
        .cmp(&stage_rank(b.stage))
        .then_with(|| b.updated.as_deref().unwrap_or("").cmp(a.updated.as_deref().unwrap_or("")))
}

/// Ответ `GET /api/p/:pid/tasks`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkTasksResponse {
    pub tasks: Vec<WorkTask>,
    pub errors: Vec<String>,
    /// Когда GitHub последний раз подтянут в локальную копию.
    #[serde(rename = "githubSyncedAt", skip_serializing_if = "Option::is_none")]
    pub github_synced_at: Option<String>,
}

pub async fn get_work_tasks(desk: &Desk, project: &WorkProject, fresh: bool) -> anyhow::Result<WorkTasksResponse> {
    let src = load_sources(desk, project, fresh).await?;
    let tasks = sorted_tasks(desk, project, &src).await;
    remember_branches(desk, project, &tasks);
    let mut r = WorkTasksResponse { tasks, errors: src.errors, github_synced_at: None };
    overlay_board(desk, project, &mut r).await;
    Ok(r)
}
