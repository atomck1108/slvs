use std::fmt::Write;

use super::*;

pub async fn get_work_task(desk: &Desk, project: &WorkProject, key: &str, fresh: bool) -> anyhow::Result<WorkTaskDetail> {
    let src = load_sources(desk, project, fresh).await?;
    let draft = draft_tasks(&src, now_millis())
        .into_iter()
        .find(|d| d.key == key)
        .ok_or_else(|| anyhow!("Задача {key} не найдена"))?;
    let mut task = build_task(project, &draft, &src.snapshots, desk.claude().stored_session_count(&project.id, &draft.key)).await;
    let mut history = None;
    // Задача своей доски: тот же вид, что в списке и на доске (доска + локальные факты).
    if draft.source == WorkSource::Board {
        let id = key.strip_prefix("agtx:").unwrap_or(key);
        let b = desk.board.get(&project.id);
        if let Some(t) = b.task(id) {
            // Ветки — из того же снимка, что у списка; нет снимка — этот (и запомнить).
            let mut stored = desk.work_sync.facts(&project.id);
            if !stored.contains_key(id) {
                stored.insert(id.to_string(), task.branches.clone());
                desk.work_sync.set_facts(&project.id, stored);
            }
            let progress = crate::board::engine::progress(desk, &project.id);
            let f = crate::task_view::facts_for(desk, &project.id, &b).remove(id).unwrap_or_default();
            task = native_task(desk, &b, t, progress.get(id), &f, task);
            history = Some(t.history.clone());
        }
    }
    let (commits, dirty_files) = commits_and_dirty(&src.snapshots, &task.branches).await;
    Ok(WorkTaskDetail { task, note_body: draft.note.map(|n| n.body), commits, dirty_files, history })
}

pub async fn get_work_repos(desk: &Desk, project: &WorkProject, fresh: bool) -> anyhow::Result<Vec<RepoInfo>> {
    let snapshots = desk.git.scan_repos(&project.id, repo_refs(project), fresh).await?;
    let tasks = get_work_tasks(desk, project, false).await.map(|r| r.tasks).unwrap_or_default();
    Ok(snapshots
        .iter()
        .map(|snap| {
            let mut info = repo_info(snap);
            info.task_keys = Some(
                tasks
                    .iter()
                    .filter(|t| t.stage != Stage::Done && t.branches.iter().any(|b| b.repo == snap.name))
                    .map(|t| t.key.clone())
                    .collect(),
            );
            info
        })
        .collect())
}

/// Снимок задачи для первого сообщения Claude.
pub fn work_task_context(project: &WorkProject, task: &WorkTask) -> String {
    let mut lines = vec![format!("Проект {}. Задача «{}» ({}), статус: {}.", project.name, task.title, task.key, task.status_label)];
    if let Some(m) = &task.board {
        let mut line = format!("Доска проекта: задача #{}, колонка {}", m.number, m.status);
        if let Some(p) = &m.phase {
            let _ = write!(line, ", агент: {p}");
        }
        if let Some(w) = &m.worktree {
            let _ = write!(line, ", рабочая копия {w}");
        }
        if let Some(a) = &m.auto_flow {
            let _ = write!(line, ", автопуть: {a}");
        }
        line.push('.');
        lines.push(line);
    }
    if let Some(a) = &task.agtx {
        let mut line = format!("Доска agtx: задача {}, колонка {}", a.id, a.status);
        if let Some(p) = &a.phase_status {
            let _ = write!(line, ", агент: {p}");
        }
        if let Some(w) = &a.worktree_path {
            let _ = write!(line, ", рабочая копия {w}");
        }
        line.push('.');
        lines.push(line);
    }
    if let Some(p) = &task.pr {
        lines.push(format!("PR #{} ({}): {}, ветка {}.", p.number, p.state.to_lowercase(), p.url, p.branch));
    }
    if let Some(i) = &task.issue {
        lines.push(format!("Issue #{} ({}): {}.", i.number, i.state.to_lowercase(), i.url));
    }
    if let Some(b) = &task.bug {
        lines.push(format!(
            "Баг №{} из реестра {}: «{}», статус «{}».",
            b.number,
            project.bugs_file.as_deref().unwrap_or("null"),
            b.where_,
            b.status
        ));
    }
    lines.push(match &task.note {
        Some(n) => format!("Заметка: {}", n.abs_path),
        None => "Заметки в Obsidian нет.".into(),
    });
    for b in &task.branches {
        let how = if task.board.is_some() { crate::task_view::describe_local(b) } else { describe_branch(b) };
        lines.push(format!("Ветка {}: {} ({}).", b.repo, b.branch, how));
    }
    lines.push(format!(
        "Готовность по панели: {}%. Следующий шаг: {}.",
        task.readiness.percent,
        task.readiness.next.as_deref().unwrap_or("всё сделано")
    ));
    format!("<desk-context>\n{}\n</desk-context>", lines.join("\n"))
}
