use super::*;

fn agtx_stage(status: &str) -> Stage {
    match status {
        "backlog" => Stage::New,
        "review" => Stage::Review,
        "done" => Stage::Done,
        _ => Stage::Dev,
    }
}

fn agtx_label(status: &str) -> String {
    match status {
        "backlog" => "Backlog",
        "planning" => "Planning",
        "running" => "Running",
        "review" => "Review",
        "done" => "Done",
        other => other,
    }
    .to_string()
}

fn phase_label(phase: &str) -> String {
    match phase {
        "working" => "работает",
        "ready" => "фаза готова",
        "blocked" => "ждёт тебя",
        "idle" => "тишина",
        "exited" => "агент вышел",
        other => other,
    }
    .to_string()
}

pub fn stage_of(d: &Draft) -> (Stage, String) {
    if let Some(a) = &d.agtx {
        let phase = a.phase_status.as_deref().map(|p| format!(" · {}", phase_label(p))).unwrap_or_default();
        return (agtx_stage(&a.status), format!("{}{phase}", agtx_label(&a.status)));
    }
    if let Some(p) = &d.pr {
        return match p.state.as_str() {
            "MERGED" => (Stage::Done, "PR влит".into()),
            "CLOSED" => (Stage::Done, "PR закрыт".into()),
            _ if p.is_draft => (Stage::Dev, "PR черновик".into()),
            _ => (Stage::Review, "PR открыт".into()),
        };
    }
    if let Some(i) = &d.issue {
        return if i.state == "OPEN" { (Stage::New, "Issue открыт".into()) } else { (Stage::Done, "Issue закрыт".into()) };
    }
    if let Some(b) = &d.bug {
        return (bug_stage(&b.status), bug_status_label(&b.status));
    }
    (Stage::Dev, d.note.as_ref().and_then(|n| n.note.status.clone()).unwrap_or_else(|| "Заметка".into()))
}

fn branch_names(d: &Draft) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let candidates = d
        .agtx
        .as_ref()
        .and_then(|a| a.branch.clone())
        .into_iter()
        .chain(d.pr.as_ref().map(|p| p.branch.clone()))
        .chain(d.note.as_ref().map(|n| n.note.branches.clone()).unwrap_or_default());
    for b in candidates {
        if !b.is_empty() && !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

pub(super) async fn branches_of(d: &Draft, snapshots: &Snapshots) -> Vec<BranchState> {
    let names = branch_names(d);
    let found: Vec<(&Arc<crate::git::RepoSnapshot>, &String)> = snapshots
        .iter()
        .filter(|s| s.error.is_none())
        .flat_map(|s| names.iter().filter(|b| s.locals.contains_key(*b) || s.remotes.contains(*b)).map(move |b| (s, b)))
        .collect();
    futures::future::join_all(found.into_iter().map(|(s, b)| async move { branch_state(s, b).await.ok() }))
        .await
        .into_iter()
        .flatten()
        .collect()
}
