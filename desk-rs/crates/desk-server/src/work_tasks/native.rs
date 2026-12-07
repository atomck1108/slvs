use super::*;

/// Задача своей доски в виде страницы задач: колонка, фаза, номер, процент, шаги, «что дальше»,
/// ветки и PR — из доски, той же функции прогресса и тех же локальных фактов, что у карточки
/// доски (`task_view.rs`). `base` — то, что собрано из источников (заметка, issue, коммиты).
pub fn native_task(
    desk: &Desk,
    b: &crate::board::store::BoardFile,
    t: &crate::board::store::Task,
    p: Option<&crate::task_progress::TaskProgress>,
    f: &crate::task_view::Facts,
    mut task: WorkTask,
) -> WorkTask {
    use crate::task_view as tv;
    let percent = p.map(|p| p.percent).unwrap_or(0);
    task.source = WorkSource::Board;
    task.stage = tv::stage(&t.status);
    task.status_label = tv::status_label(t);
    task.title = t.title.clone();
    task.updated = Some(t.updated_at.clone());
    task.agtx = None;
    if !f.branches.is_empty() {
        task.branches = f.branches.clone();
    }
    if let Some(pr) = &f.pr {
        task.pr = Some(pr.clone());
    }
    task.url = task.pr.as_ref().map(|p| p.url.clone()).or_else(|| t.pr_url.clone()).or_else(|| task.issue.as_ref().map(|i| i.url.clone()));
    task.readiness = tv::readiness(t, b, f, percent);
    task.board = Some(BoardMark {
        id: t.id.clone(),
        number: t.number,
        status: t.status.clone(),
        phase: t.phase_status.clone(),
        frozen: t.frozen,
        curator: t.curator,
        priority: t.priority.as_str().to_string(),
        percent,
        approximate: p.is_none_or(|p| p.approximate),
        progress_source: p.map(|p| p.source.clone()).unwrap_or_else(|| "phase".into()),
        agtx_id: t.agtx_ref.clone().or_else(|| t.agtx.as_ref().map(|o| o.task_id.clone())).filter(|s| !s.is_empty()),
        dormant: b.dormant(t),
        pending_phase: t.pending_phase.clone(),
        blocked_reason: t.blocked_reason.clone(),
        description: crate::uploads::with_attachments_block(&t.description, &t.attachments),
        repo: t.repo_name.clone(),
        branch: t.branch.clone(),
        base_branch: t.base_branch.clone(),
        worktree: t.worktree.clone(),
        session_id: crate::board::session::alive(desk, t.session_id.as_deref()).map(|s| s.id),
        has_session: t.sdk_session_id.is_some() || t.session_id.is_some(),
        last_report: t.last_report.clone(),
        pr_number: t.pr_number.or(f.pr.as_ref().map(|p| p.number)),
        git_policy: if f.merge { "merge" } else { "ask" }.into(),
        auto: f.auto && f.merge,
        auto_flow: tv::auto_flow(t, f),
        redmine: t.redmine,
        ext: t.ext.clone(),
    });
    task
}

/// Задачи своей доски поверх (кэшированной) страницы: всё живое — из доски ([`native_task`]);
/// удалённые с доски уходят, новые появляются.
pub async fn overlay_board(desk: &Desk, project: &WorkProject, resp: &mut WorkTasksResponse) {
    if !crate::board::native(&desk.config(), &project.id) {
        return;
    }
    let b = desk.board.get(&project.id);
    let progress = crate::board::engine::progress(desk, &project.id);
    let mut facts = crate::task_view::facts_for(desk, &project.id, &b);
    let (own, rest): (Vec<WorkTask>, Vec<WorkTask>) =
        std::mem::take(&mut resp.tasks).into_iter().partition(|t| matches!(t.source, WorkSource::Agtx | WorkSource::Board));
    resp.tasks = rest;
    let mut old: std::collections::HashMap<String, WorkTask> = own.into_iter().map(|t| (t.key.clone(), t)).collect();
    let empty: Snapshots = Arc::new(Vec::new());
    let backend = desk.claude();
    for t in &b.tasks {
        let key = board_key(&t.id);
        let base = match old.remove(&key) {
            Some(w) => w,
            None => {
                let mut d = Draft::new(key.clone(), WorkSource::Board, t.title.clone());
                d.agtx = Some(crate::board::engine::to_agtx(&b, t));
                build_task(project, &d, &empty, backend.stored_session_count(&project.id, &key)).await
            }
        };
        let f = facts.remove(&t.id).unwrap_or_default();
        resp.tasks.push(native_task(desk, &b, t, progress.get(&t.id), &f, base));
    }
    resp.tasks.sort_by(compare);
}

/// Запомнить ветки задач своей доски из свежего снимка git (для прогресса и подробностей).
pub(super) fn remember_branches(desk: &Desk, project: &WorkProject, tasks: &[WorkTask]) {
    if !crate::board::native(&desk.config(), &project.id) {
        return;
    }
    let ids: std::collections::HashSet<String> = desk.board.get(&project.id).tasks.iter().map(|t| t.id.clone()).collect();
    let map = tasks
        .iter()
        .filter_map(|t| {
            let id = t.key.strip_prefix("agtx:")?;
            ids.contains(id).then(|| (id.to_string(), t.branches.clone()))
        })
        .collect();
    desk.work_sync.set_facts(&project.id, map);
}
