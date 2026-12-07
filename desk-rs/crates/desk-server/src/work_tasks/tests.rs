use super::*;
use crate::obsidian::parse_task_note;

fn agtx_task(id: &str, status: &str, branch: Option<&str>, pr: Option<i64>) -> AgtxTask {
    AgtxTask {
        id: id.into(),
        title: format!("Задача {id}"),
        description: None,
        status: status.into(),
        agent: None,
        phase_status: Some("ready".into()),
        phase_age_secs: None,
        agent_state: None,
        blocked_reason: None,
        branch: branch.map(String::from),
        pr_number: pr,
        pr_url: None,
        worktree_path: None,
        deps_satisfied: true,
        referenced_tasks: vec![],
        escalation: None,
        updated_at: Some("2026-11-01T00:00:00Z".into()),
        ..AgtxTask::default()
    }
}

fn pr(number: i64, state: &str, branch: &str, closes: &[i64]) -> GithubPr {
    GithubPr {
        number,
        title: format!("PR {number}"),
        state: state.into(),
        url: format!("https://gh/pull/{number}"),
        branch: branch.into(),
        is_draft: false,
        review_decision: None,
        updated_at: "2026-11-02T00:00:00Z".into(),
        merged_at: None,
        closes: closes.to_vec(),
        body: String::new(),
    }
}

fn issue(number: i64, state: &str) -> GithubIssue {
    GithubIssue { number, title: format!("Issue {number}"), state: state.into(), url: format!("https://gh/issues/{number}"), labels: vec![], updated_at: "2020-01-01T00:00:00Z".into(), body: String::new() }
}

#[test]
fn drafts_link_sources() {
    let now = parse_date_ms("2026-11-10T00:00:00Z").unwrap();
    let note_bug = parse_task_note("/v", "V", "M/Баг.md", "---\nbug: 2\n---\n## Разбор по коду\n- x\n").unwrap();
    let note_branch = parse_task_note("/v", "V", "M/Ветка.md", "---\nbranch: feat/a\n---\n").unwrap();
    let note_alone = parse_task_note("/v", "V", "M/Сама.md", "---\nstatus: идея\n---\n").unwrap();
    let src = WorkSources {
        snapshots: Arc::new(vec![]),
        agtx: vec![agtx_task("t1", "running", Some("feat/a"), None)],
        issues: vec![issue(5, "OPEN"), issue(6, "CLOSED"), issue(7, "CLOSED")],
        prs: vec![pr(10, "OPEN", "feat/a", &[5]), pr(11, "OPEN", "fix/b", &[]), pr(12, "MERGED", "old", &[])],
        bugs: vec![
            BugEntry { number: 1, date: "2020-01-01".into(), title: "Старый".into(), where_: "w".into(), found_by: "f".into(), status: "исправлен".into(), commit: "abc".into() },
            BugEntry { number: 2, date: "2020-01-01".into(), title: "С заметкой".into(), where_: "w".into(), found_by: "f".into(), status: "исправлен".into(), commit: "def".into() },
        ],
        notes: vec![note_bug, note_branch, note_alone],
        errors: vec![],
        native: false,
        agtx_refs: Default::default(),
    };
    let drafts = draft_tasks(&src, now);
    let keys: Vec<&str> = drafts.iter().map(|d| d.key.as_str()).collect();
    assert_eq!(keys, vec!["agtx:t1", "pr:11", "pr:12", "bug:2", "note:M/Сама.md"]);
    let t1 = &drafts[0];
    assert_eq!(t1.pr.as_ref().map(|p| p.number), Some(10));
    // PR 10 закрывает issue 5: оба уходят в задачу agtx, отдельной задачи issue:5 нет.
    assert_eq!(t1.issue.as_ref().map(|i| i.number), Some(5));
    assert_eq!(t1.note.as_ref().map(|n| n.note.rel_path.as_str()), Some("M/Ветка.md"));
    assert_eq!(drafts[3].note.as_ref().map(|n| n.note.rel_path.as_str()), Some("M/Баг.md"));

    let (stage, label) = stage_of(t1);
    assert_eq!((stage, label.as_str()), (Stage::Dev, "Running · фаза готова"));
    let r = work_readiness(t1, stage, &[], true);
    assert_eq!(r.steps.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), vec!["analysis", "branch", "code", "review", "merged", "closed"]);
    assert_eq!(r.next.as_deref(), Some("Код готов — перевести в Review"));
    let bug = &drafts[3];
    let (bs, bl) = stage_of(bug);
    assert_eq!((bs, bl.as_str()), (Stage::Done, "исправлен"));
    assert_eq!(work_readiness(bug, bs, &[], false).percent, 100);
}
