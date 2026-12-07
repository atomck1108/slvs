use super::*;

const RECENT_MS: i64 = 21 * 24 * 60 * 60_000;

fn recent(date: Option<&str>, now: i64) -> bool {
    date.and_then(parse_date_ms).is_some_and(|t| now - t < RECENT_MS)
}

#[derive(Debug, Clone)]
pub struct Draft {
    pub key: String,
    pub source: WorkSource,
    pub title: String,
    pub agtx: Option<AgtxTask>,
    pub pr: Option<GithubPr>,
    pub issue: Option<GithubIssue>,
    pub bug: Option<BugEntry>,
    pub note: Option<TaskNoteDetail>,
}

impl Draft {
    pub fn new(key: String, source: WorkSource, title: String) -> Draft {
        Draft { key, source, title, agtx: None, pr: None, issue: None, bug: None, note: None }
    }
}

/// Задачи страницы. У проекта со своей доской баги реестра и заметки — не задачи: открытые
/// перенесены на доску (`board::migrate::import_legacy`), остаются заметки при задачах доски,
/// issues и PR.
pub fn draft_tasks(src: &WorkSources, now: i64) -> Vec<Draft> {
    let mut drafts = link_drafts(src, now);
    if src.native {
        drafts.retain(|d| !matches!(d.source, WorkSource::Bug | WorkSource::Note));
    }
    drafts
}

/// Сводит источники в задачи: задача agtx забирает свой PR, PR — свои issues, заметка прилипает к
/// тому, на что ссылается.
pub fn link_drafts(src: &WorkSources, now: i64) -> Vec<Draft> {
    let mut drafts: Vec<Draft> = Vec::new();
    let mut used_pr: Vec<i64> = Vec::new();
    let mut used_issue: Vec<i64> = Vec::new();
    let mut used_note: Vec<String> = Vec::new();
    let issue_of = |pr: Option<&GithubPr>, used: &mut Vec<i64>| -> Option<GithubIssue> {
        let issue = pr?.closes.iter().find_map(|c| src.issues.iter().find(|i| i.number == *c))?;
        used.push(issue.number);
        Some(issue.clone())
    };

    for t in &src.agtx {
        let pr = src
            .prs
            .iter()
            .find(|p| Some(p.number) == t.pr_number || t.branch.as_deref().is_some_and(|b| !b.is_empty() && p.branch == b))
            .cloned();
        if let Some(p) = &pr {
            used_pr.push(p.number);
        }
        let source = if src.native { WorkSource::Board } else { WorkSource::Agtx };
        let mut d = Draft::new(board_key(&t.id), source, t.title.clone());
        d.issue = issue_of(pr.as_ref(), &mut used_issue);
        d.agtx = Some(t.clone());
        d.pr = pr;
        drafts.push(d);
    }
    for pr in &src.prs {
        if used_pr.contains(&pr.number) {
            continue;
        }
        if pr.state != "OPEN" && !recent(pr.merged_at.as_deref().or(Some(&pr.updated_at)), now) {
            continue;
        }
        let mut d = Draft::new(format!("pr:{}", pr.number), WorkSource::Pr, pr.title.clone());
        d.issue = issue_of(Some(pr), &mut used_issue);
        d.pr = Some(pr.clone());
        drafts.push(d);
    }
    for issue in &src.issues {
        if used_issue.contains(&issue.number) {
            continue;
        }
        let linked = src.notes.iter().any(|n| n.note.issue == Some(issue.number));
        if issue.state != "OPEN" && !recent(Some(&issue.updated_at), now) && !linked {
            continue;
        }
        let mut d = Draft::new(format!("issue:{}", issue.number), WorkSource::Issue, issue.title.clone());
        d.issue = Some(issue.clone());
        drafts.push(d);
    }
    for bug in &src.bugs {
        let linked = src.notes.iter().any(|n| n.note.bug == Some(bug.number));
        if bug_stage(&bug.status) == Stage::Done && !recent(Some(&bug.date), now) && !linked {
            continue;
        }
        let mut d = Draft::new(format!("bug:{}", bug.number), WorkSource::Bug, bug.title.clone());
        d.bug = Some(bug.clone());
        drafts.push(d);
    }

    // Заметки: по ссылкам во frontmatter, иначе по ветке, иначе отдельной задачей.
    for note in &src.notes {
        let n = &note.note;
        let pos = drafts
            .iter()
            .position(|d| {
                // Своя доска: `board: <id>`; заметки старой доски agtx — по id или прежнему номеру agtx.
                d.agtx.as_ref().is_some_and(|a| {
                    n.board_id.as_deref() == Some(a.id.as_str())
                        || n.agtx_id.as_deref().is_some_and(|x| x == a.id || src.agtx_refs.get(&a.id).is_some_and(|r| r == x))
                })
            })
            .or_else(|| drafts.iter().position(|d| n.issue.is_some() && d.issue.as_ref().map(|i| i.number) == n.issue))
            .or_else(|| drafts.iter().position(|d| n.bug.is_some() && d.bug.as_ref().map(|b| b.number) == n.bug))
            .or_else(|| {
                drafts.iter().position(|d| {
                    n.branches.iter().any(|b| {
                        d.agtx.as_ref().and_then(|a| a.branch.as_ref()) == Some(b) || d.pr.as_ref().map(|p| &p.branch) == Some(b)
                    })
                })
            });
        if let Some(i) = pos {
            if drafts[i].note.is_none() {
                drafts[i].note = Some(note.clone());
                used_note.push(n.rel_path.clone());
            }
        }
    }
    for note in &src.notes {
        if used_note.contains(&note.note.rel_path) {
            continue;
        }
        let mut d = Draft::new(format!("note:{}", note.note.rel_path), WorkSource::Note, note.note.title.clone());
        d.note = Some(note.clone());
        drafts.push(d);
    }
    drafts
}
