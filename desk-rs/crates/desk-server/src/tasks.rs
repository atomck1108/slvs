//! Задачи Redmine: Redmine + заметки + ветки — порт `tasks.ts`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::config::ProjectHints;
use crate::desk::Desk;
use crate::git::{branch_commits, branch_state, current_branch_tracking, task_id_from_branch, web_url_of, RepoSnapshot, Snapshots};
use crate::readiness::{compute_readiness, ReadinessInput};
use crate::types::{
    BranchState, CommitInfo, ProjectSource, RedmineIssue, RepoInfo, Stage, TaskDetail, TaskNoteDetail, TaskProject, TaskSummary,
};
use crate::util::{now_millis, parse_date_ms};

const STAGE_ORDER: [Stage; 6] = [Stage::Dev, Stage::Review, Stage::Test, Stage::New, Stage::Deploy, Stage::Done];
const PRIORITY_ORDER: [&str; 5] = ["Немедленный", "Срочный", "Высокий", "Нормальный", "Низкий"];
const RECENT_DONE_MS: i64 = 21 * 24 * 60 * 60_000;

pub fn stage_rank(s: Stage) -> usize {
    STAGE_ORDER.iter().position(|x| *x == s).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRef {
    pub repo: String,
    pub branch: String,
}

/// Ветки задач во всех репозиториях: локальные и те, что есть только на origin.
pub fn index_branches(snapshots: &[Arc<RepoSnapshot>]) -> IndexMap<i64, Vec<BranchRef>> {
    let mut index: IndexMap<i64, Vec<BranchRef>> = IndexMap::new();
    for snap in snapshots {
        let mut names: Vec<&String> = snap.locals.keys().collect();
        for r in &snap.remotes {
            if !snap.locals.contains_key(r) {
                names.push(r);
            }
        }
        for branch in names {
            let Some(id) = task_id_from_branch(branch) else { continue };
            index.entry(id).or_default().push(BranchRef { repo: snap.name.clone(), branch: branch.clone() });
        }
    }
    index
}

pub fn guess_projects(issue: Option<&RedmineIssue>, repos: &HashSet<String>, hints: &ProjectHints) -> Vec<String> {
    let Some(issue) = issue else { return vec![] };
    let mut found: Vec<String> = Vec::new();
    let mut add = |r: &String| {
        if !found.contains(r) {
            found.push(r.clone());
        }
    };
    for v in &issue.vectors {
        for r in hints.vectors.get(v).into_iter().flatten() {
            add(r);
        }
    }
    for r in hints.redmine_projects.get(&issue.project).into_iter().flatten() {
        add(r);
    }
    let subject = format!(" {} ", issue.subject.to_lowercase());
    for (kw, list) in &hints.keywords {
        if subject.contains(&kw.to_lowercase()) {
            for r in list {
                add(r);
            }
        }
    }
    found.into_iter().filter(|r| repos.contains(r)).collect()
}

/// Всё, из чего собираются задачи.
pub struct Sources {
    pub snapshots: Snapshots,
    pub notes: Vec<TaskNoteDetail>,
    pub issues: HashMap<i64, RedmineIssue>,
    pub branch_index: IndexMap<i64, Vec<BranchRef>>,
    pub ids: Vec<i64>,
    pub redmine_error: Option<String>,
}

fn push_unique(v: &mut Vec<i64>, x: i64) {
    if !v.contains(&x) {
        v.push(x);
    }
}

pub async fn load_sources(desk: &Desk, fresh: bool) -> anyhow::Result<Sources> {
    let snapshots = desk.git.scan_all(fresh).await?;
    let notes = desk.obsidian.list_task_notes()?;
    let branch_index = index_branches(&snapshots);
    let snap_by_name: HashMap<&str, &Arc<RepoSnapshot>> = snapshots.iter().map(|s| (s.name.as_str(), s)).collect();

    let mut issues = HashMap::new();
    let mut redmine_error = None;
    let mine = match desk.redmine.my_open_issues(fresh).await {
        Ok(m) => m,
        Err(e) => {
            redmine_error = Some(format!("{e:#}"));
            vec![]
        }
    };
    for i in &mine {
        issues.insert(i.id, i.clone());
    }
    let note_ids: Vec<i64> = notes.iter().filter_map(|n| n.note.task_id).collect();
    // Ветки без заметки и не из «моих» берём, только если в них есть локальная работа.
    let branch_ids: Vec<i64> = branch_index
        .iter()
        .filter(|(_, refs)| {
            refs.iter().any(|r| {
                snap_by_name.get(r.repo.as_str()).is_some_and(|s| {
                    s.locals.contains_key(&r.branch)
                        && (s.current_branch.as_deref() == Some(&r.branch) || !s.merge_subjects.iter().any(|m| m.contains(&r.branch)))
                })
            })
        })
        .map(|(id, _)| *id)
        .collect();
    let mut extra: Vec<i64> = Vec::new();
    for id in note_ids.iter().chain(branch_ids.iter()) {
        if !issues.contains_key(id) {
            push_unique(&mut extra, *id);
        }
    }
    if redmine_error.is_none() && !extra.is_empty() {
        match desk.redmine.issues_by_ids(&extra, fresh).await {
            Ok(list) => {
                for i in list {
                    issues.insert(i.id, i);
                }
            }
            Err(e) => redmine_error = Some(format!("{e:#}")),
        }
    }
    let mut ids: Vec<i64> = Vec::new();
    for id in mine.iter().map(|i| i.id).chain(note_ids.iter().copied()).chain(branch_ids.iter().copied()) {
        push_unique(&mut ids, id);
    }
    // Ветки-сироты не показываем, если про них ничего не известно.
    let ids = ids.into_iter().filter(|id| issues.contains_key(id) || note_ids.contains(id) || redmine_error.is_some()).collect();
    Ok(Sources { snapshots, notes, issues, branch_index, ids, redmine_error })
}

/// Задача по номеру из источников; `sessions` — сколько сессий Claude у задачи.
pub async fn build_task(id: i64, src: &Sources, hints: &ProjectHints, sessions: usize) -> (TaskSummary, Option<TaskNoteDetail>) {
    let issue = src.issues.get(&id);
    let note = src.notes.iter().find(|n| n.note.task_id == Some(id));
    let repo_names: HashSet<String> = src.snapshots.iter().map(|s| s.name.clone()).collect();

    let mut refs: Vec<BranchRef> = src.branch_index.get(&id).cloned().unwrap_or_default();
    for branch in note.map(|n| n.note.branches.clone()).unwrap_or_default() {
        for snap in src.snapshots.iter() {
            let has = snap.locals.contains_key(&branch) || snap.remotes.contains(&branch);
            if has && !refs.iter().any(|r| r.repo == snap.name && r.branch == branch) {
                refs.push(BranchRef { repo: snap.name.clone(), branch: branch.clone() });
            }
        }
    }
    let branches: Vec<BranchState> = futures::future::join_all(refs.iter().map(|r| async move {
        let snap = src.snapshots.iter().find(|s| s.name == r.repo)?;
        if snap.error.is_some() {
            return None;
        }
        branch_state(snap, &r.branch).await.ok()
    }))
    .await
    .into_iter()
    .flatten()
    .collect();

    let mut projects: Vec<TaskProject> = Vec::new();
    let add = |projects: &mut Vec<TaskProject>, name: &str, source: ProjectSource| {
        if !projects.iter().any(|p| p.name == name) {
            projects.push(TaskProject { name: name.into(), source, known: repo_names.contains(name) });
        }
    };
    for p in note.map(|n| n.note.projects.clone()).unwrap_or_default() {
        add(&mut projects, &p, ProjectSource::Note);
    }
    for b in &branches {
        add(&mut projects, &b.repo, ProjectSource::Branch);
    }
    if projects.is_empty() {
        for p in guess_projects(issue, &repo_names, hints) {
            add(&mut projects, &p, ProjectSource::Guess);
        }
    }

    let readiness = compute_readiness(ReadinessInput {
        stage: issue.map(|i| i.stage),
        status_name: issue.map(|i| i.status.name.as_str()),
        note: note.map(|n| &n.note),
        projects: &projects,
        branches: &branches,
    });
    let summary = TaskSummary {
        id,
        title: note
            .map(|n| n.note.title.clone())
            .or_else(|| issue.map(|i| i.subject.clone()))
            .unwrap_or_else(|| format!("Задача {id}")),
        stage: issue.map(|i| i.stage).unwrap_or(Stage::Dev),
        redmine: issue.cloned(),
        note: note.map(|n| n.note.clone()),
        projects,
        branches,
        readiness,
        sessions,
        last_agent_at: None,
    };
    (summary, note.cloned())
}

fn priority_rank(t: &TaskSummary) -> usize {
    let p = t.redmine.as_ref().map(|r| r.priority.as_str()).unwrap_or("Нормальный");
    PRIORITY_ORDER.iter().position(|x| *x == p).unwrap_or(PRIORITY_ORDER.len())
}

pub fn compare_tasks(a: &TaskSummary, b: &TaskSummary) -> std::cmp::Ordering {
    stage_rank(a.stage)
        .cmp(&stage_rank(b.stage))
        .then(priority_rank(a).cmp(&priority_rank(b)))
        .then_with(|| {
            let ua = a.redmine.as_ref().map(|r| r.updated_on.as_str()).unwrap_or("");
            let ub = b.redmine.as_ref().map(|r| r.updated_on.as_str()).unwrap_or("");
            ub.cmp(ua)
        })
}

/// Закрытые задачи показываем, только если по ним есть заметка, открытая ветка или свежая активность.
pub fn is_relevant(t: &TaskSummary, now: i64) -> bool {
    if t.stage != Stage::Done {
        return true;
    }
    if t.note.is_some() || t.branches.iter().any(|b| b.is_current) {
        return true;
    }
    t.redmine
        .as_ref()
        .and_then(|r| parse_date_ms(&r.updated_on))
        .is_some_and(|u| now - u < RECENT_DONE_MS)
}

/// Ответ `GET /api/tasks`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TasksResponse {
    pub tasks: Vec<TaskSummary>,
    pub redmine_error: Option<String>,
}

/// Последняя активность чатов задачи (`lastActiveAt` сохранённых сессий; ISO-строки сравнимы).
fn last_agent_at(desk: &Desk, id: i64) -> Option<String> {
    let cfg = desk.config();
    let pid = cfg.redmine_project()?.id.as_str();
    desk.claude().stored_sessions(pid, Some(&id.to_string())).into_iter().map(|s| s.last_active_at).filter(|t| !t.is_empty()).max()
}

fn sessions_of(desk: &Desk, id: i64) -> usize {
    let cfg = desk.config();
    let Some(p) = cfg.redmine_project() else { return 0 };
    desk.claude().stored_session_count(&p.id, &id.to_string())
}

pub async fn get_tasks(desk: &Desk, fresh: bool) -> anyhow::Result<TasksResponse> {
    let src = load_sources(desk, fresh).await?;
    let hints = &desk.config().project_hints;
    let built = futures::future::join_all(src.ids.iter().map(|id| build_task(*id, &src, hints, sessions_of(desk, *id)))).await;
    let now = now_millis();
    let mut tasks: Vec<TaskSummary> = built.into_iter().map(|(s, _)| s).filter(|t| is_relevant(t, now)).collect();
    for t in &mut tasks {
        t.last_agent_at = last_agent_at(desk, t.id);
    }
    tasks.sort_by(compare_tasks);
    Ok(TasksResponse { tasks, redmine_error: src.redmine_error })
}

pub async fn get_task(desk: &Desk, id: i64, fresh: bool) -> anyhow::Result<TaskDetail> {
    let mut src = load_sources(desk, fresh).await?;
    if !src.ids.contains(&id) {
        src.ids.push(id);
    }
    if !src.issues.contains_key(&id) && src.redmine_error.is_none() {
        if let Ok(list) = desk.redmine.issues_by_ids(&[id], fresh).await {
            for i in list {
                src.issues.insert(i.id, i);
            }
        }
    }
    let (summary, note) = build_task(id, &src, &desk.config().project_hints, sessions_of(desk, id)).await;
    let redmine_detail = if summary.redmine.is_some() { desk.redmine.issue_detail(id, fresh).await.ok() } else { None };
    let (commits, dirty_files) = commits_and_dirty(&src.snapshots, &summary.branches).await;
    Ok(TaskDetail { note_body: note.map(|n| n.body), summary, redmine_detail, commits, dirty_files })
}

/// Коммиты веток и незакоммиченные файлы открытых веток.
pub async fn commits_and_dirty(
    snapshots: &Snapshots,
    branches: &[BranchState],
) -> (BTreeMap<String, Vec<CommitInfo>>, BTreeMap<String, Vec<String>>) {
    let mut commits = BTreeMap::new();
    let mut dirty = BTreeMap::new();
    let results = futures::future::join_all(branches.iter().map(|b| async move {
        let snap = snapshots.iter().find(|s| s.name == b.repo)?;
        let list = branch_commits(snap, &b.branch).await.unwrap_or_default();
        let files = (b.is_current && !snap.dirty_files.is_empty()).then(|| snap.dirty_files.iter().take(40).cloned().collect::<Vec<_>>());
        Some((format!("{}:{}", b.repo, b.branch), list, b.repo.clone(), files))
    }))
    .await;
    for (key, list, repo, files) in results.into_iter().flatten() {
        commits.insert(key, list);
        if let Some(f) = files {
            dirty.insert(repo, f);
        }
    }
    (commits, dirty)
}

pub fn repo_info(snap: &RepoSnapshot) -> RepoInfo {
    let (has_upstream, ahead, behind) = current_branch_tracking(snap);
    let current = snap.current_branch.as_ref().and_then(|b| snap.locals.get(b));
    RepoInfo {
        name: snap.name.clone(),
        path: snap.path.clone(),
        remote_url: snap.remote_url.clone(),
        web_url: web_url_of(snap.remote_url.as_deref()),
        base: snap.base.clone(),
        current_branch: snap.current_branch.clone(),
        dirty: snap.dirty_files.len() as i64,
        ahead,
        behind,
        has_upstream,
        last_commit: current.map(|l| CommitInfo { hash: l.hash.clone(), subject: l.subject.clone(), date: l.date.clone() }),
        last_fetch: snap.last_fetch.clone(),
        meta: None,
        task_ids: vec![],
        task_keys: None,
        error: snap.error.clone(),
    }
}

pub async fn get_repos(desk: &Desk, fresh: bool) -> anyhow::Result<Vec<RepoInfo>> {
    let snapshots = desk.git.scan_all(fresh).await?;
    let metas = desk.obsidian.list_project_notes()?;
    let tasks = get_tasks(desk, false).await.map(|r| r.tasks).unwrap_or_default();
    Ok(snapshots
        .iter()
        .map(|snap| {
            let mut info = repo_info(snap);
            info.meta = metas.get(&snap.name).cloned();
            // Догадки по вектору сюда не попадают: только заметки и ветки.
            info.task_ids = tasks
                .iter()
                .filter(|t| t.stage != Stage::Done && t.projects.iter().any(|p| p.name == snap.name && p.source != ProjectSource::Guess))
                .map(|t| t.id)
                .collect();
            info
        })
        .collect())
}

/// Короткая сводка о задаче для первого сообщения Claude.
pub fn task_context(task: &TaskSummary) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(match &task.redmine {
        Some(r) => format!(
            "Задача #{}: «{}». {}, статус Redmine «{}», приоритет {}. {}",
            task.id, r.subject, r.tracker, r.status.name, r.priority, r.url
        ),
        None => format!("Задача #{} (в Redmine не найдена).", task.id),
    });
    match &task.note {
        Some(n) => lines.push(format!(
            "Заметка: {}{}",
            n.abs_path,
            n.status.as_ref().map(|s| format!(" (статус в заметке: {s})")).unwrap_or_default()
        )),
        None => lines.push("Заметки в Obsidian пока нет.".into()),
    }
    if !task.projects.is_empty() {
        let label = |s: ProjectSource| match s {
            ProjectSource::Note => "из заметки",
            ProjectSource::Branch => "есть ветка",
            ProjectSource::Guess => "предположение по вектору",
        };
        lines.push(format!(
            "Проекты: {}",
            task.projects.iter().map(|p| format!("{} ({})", p.name, label(p.source))).collect::<Vec<_>>().join(", ")
        ));
    }
    for b in &task.branches {
        let mut state = vec![
            if b.is_current { "открыта сейчас".to_string() } else { "не открыта".into() },
            format!("{} коммитов к {}", b.ahead, b.base),
        ];
        if b.dirty != 0 {
            state.push(format!("{} файлов не закоммичено", b.dirty));
        }
        state.push(if b.merged {
            "влита".into()
        } else if b.on_remote {
            match b.unpushed {
                Some(n) if n != 0 => format!("{n} не запушено"),
                _ => "на origin".into(),
            }
        } else {
            "нет на origin".into()
        });
        lines.push(format!("Ветка {}: {} ({})", b.repo, b.branch, state.join(", ")));
    }
    lines.push(format!(
        "Готовность по панели: {}%. Следующий шаг: {}.",
        task.readiness.percent,
        task.readiness.next.as_deref().unwrap_or("всё сделано")
    ));
    format!("<desk-context>\n{}\n</desk-context>", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::LocalBranch;
    use crate::obsidian::parse_task_note;
    use crate::readiness::tests::branch;
    use crate::types::IssueStatus;

    fn issue(id: i64, status: &str, stage: Stage, priority: &str, vectors: &[&str]) -> RedmineIssue {
        RedmineIssue {
            id,
            url: format!("https://r/issues/{id}"),
            subject: format!("Тема {id} лендинг"),
            tracker: "Фича".into(),
            status: IssueStatus { id: 1, name: status.into(), is_closed: stage == Stage::Done },
            stage,
            priority: priority.into(),
            project: "Acme".into(),
            author: "A".into(),
            assigned_to: None,
            vectors: vectors.iter().map(|s| s.to_string()).collect(),
            created_on: "2026-01-01T00:00:00Z".into(),
            updated_on: "2026-01-02T00:00:00Z".into(),
            ext: Default::default(),
        }
    }

    fn snapshot(name: &str, locals: &[&str], current: Option<&str>) -> Arc<RepoSnapshot> {
        let mut s = RepoSnapshot { name: name.into(), path: format!("/r/{name}"), ..Default::default() };
        for l in locals {
            s.locals.insert(
                l.to_string(),
                LocalBranch { name: l.to_string(), hash: "abc".into(), upstream: None, track: String::new(), date: "d".into(), subject: "s".into() },
            );
        }
        s.current_branch = current.map(String::from);
        Arc::new(s)
    }

    #[tokio::test]
    async fn assembles_task_from_fixtures() {
        let client = snapshot("client", &["feat/12345-icon", "main"], Some("feat/12345-icon"));
        let mut b = branch("client", "feat/12345-icon");
        b.ahead = 1;
        b.is_current = true;
        client.branch_cache.lock().unwrap().insert("feat/12345-icon".into(), b);
        let server = snapshot("server", &[], None);
        let snapshots: Snapshots = Arc::new(vec![client, server]);
        let note = parse_task_note(
            "/v",
            "V",
            "T/12345 Иконка.md",
            "---\ntask_id: 12345\nprojects: [\"[[client]]\", \"[[server]]\"]\n---\n## Разбор по коду\n- сделать\n",
        )
        .unwrap();
        let mut issues = HashMap::new();
        issues.insert(12345, issue(12345, "В работе", Stage::Dev, "Высокий", &[]));
        let src = Sources {
            branch_index: index_branches(&snapshots),
            snapshots,
            notes: vec![note],
            issues,
            ids: vec![12345],
            redmine_error: None,
        };
        assert_eq!(src.branch_index[&12345], vec![BranchRef { repo: "client".into(), branch: "feat/12345-icon".into() }]);
        let (t, note) = build_task(12345, &src, &ProjectHints::default(), 2).await;
        assert!(note.is_some());
        assert_eq!(t.title, "Иконка");
        assert_eq!(t.stage, Stage::Dev);
        assert_eq!(t.sessions, 2);
        assert_eq!(t.projects.iter().map(|p| (p.name.as_str(), p.source)).collect::<Vec<_>>(), vec![("client", ProjectSource::Note), ("server", ProjectSource::Note)]);
        assert_eq!(t.readiness.steps[1].detail, "client: feat/12345-icon. Нет ветки в: server");
        assert_eq!(t.readiness.next.as_deref(), Some("Создать ветки в: server"));
        let ctx = task_context(&t);
        assert!(ctx.starts_with("<desk-context>\nЗадача #12345: «Тема 12345 лендинг». Фича, статус Redmine «В работе», приоритет Высокий."));
        assert!(ctx.contains("Ветка client: feat/12345-icon (открыта сейчас, 1 коммитов к origin/develop, нет на origin)"));
    }

    #[tokio::test]
    async fn guesses_projects_and_sorts() {
        let snapshots: Snapshots = Arc::new(vec![snapshot("client", &[], None), snapshot("nextjs-client", &[], None)]);
        let mut hints = ProjectHints::default();
        hints.vectors.insert("Front".into(), vec!["client".into(), "absent".into()]);
        hints.keywords.insert("лендинг".into(), vec!["nextjs-client".into()]);
        let mut issues = HashMap::new();
        issues.insert(1, issue(1, "Новая", Stage::New, "Нормальный", &["Front"]));
        issues.insert(2, issue(2, "В работе", Stage::Dev, "Низкий", &[]));
        issues.insert(3, issue(3, "В работе", Stage::Dev, "Срочный", &[]));
        let src = Sources { branch_index: IndexMap::new(), snapshots, notes: vec![], issues, ids: vec![1, 2, 3], redmine_error: None };
        let (t1, _) = build_task(1, &src, &hints, 0).await;
        assert_eq!(t1.projects.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["client", "nextjs-client"]);
        assert!(t1.projects.iter().all(|p| p.source == ProjectSource::Guess));
        let mut all = [t1, build_task(2, &src, &hints, 0).await.0, build_task(3, &src, &hints, 0).await.0];
        all.sort_by(compare_tasks);
        assert_eq!(all.iter().map(|t| t.id).collect::<Vec<_>>(), vec![3, 2, 1]);
        let mut done = all[0].clone();
        done.stage = Stage::Done;
        assert!(!is_relevant(&done, parse_date_ms("2026-03-01T00:00:00Z").unwrap()));
        assert!(is_relevant(&done, parse_date_ms("2026-01-05T00:00:00Z").unwrap()));
    }
}
