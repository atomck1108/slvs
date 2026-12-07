//! Шаги готовности и следующий шаг — порт `readiness.ts` (чистые функции).

use crate::types::{BranchState, ProjectSource, Readiness, ReadinessStep, Stage, StepState, TaskNote, TaskProject};
use crate::util::plural;

pub fn files(n: i64) -> String {
    plural(n, "файл", "файла", "файлов")
}

pub fn commits(n: i64) -> String {
    plural(n, "коммит", "коммита", "коммитов")
}

pub fn describe_branch(b: &BranchState) -> String {
    if b.merged {
        return "влита".into();
    }
    let mut parts = vec![if b.ahead != 0 { commits(b.ahead) } else { "без коммитов".into() }];
    if b.dirty != 0 {
        parts.push(format!("{} не закоммичено", files(b.dirty)));
    }
    if b.ahead != 0 {
        if !b.on_remote {
            parts.push("нет на origin".into());
        } else if b.unpushed.unwrap_or(0) != 0 {
            parts.push(format!("{} не запушено", commits(b.unpushed.unwrap_or(0))));
        } else {
            parts.push("запушено".into());
        }
    }
    parts.join(", ")
}

/// done, если подходят все; partial, если часть; иначе todo.
pub fn share<T>(items: &[T], ok: impl Fn(&T) -> bool) -> StepState {
    let count = items.iter().filter(|x| ok(x)).count();
    if !items.is_empty() && count == items.len() {
        StepState::Done
    } else if count > 0 {
        StepState::Partial
    } else {
        StepState::Todo
    }
}

pub struct ReadinessInput<'a> {
    pub stage: Option<Stage>,
    pub status_name: Option<&'a str>,
    pub note: Option<&'a TaskNote>,
    pub projects: &'a [TaskProject],
    pub branches: &'a [BranchState],
}

pub(crate) struct Steps(pub Vec<ReadinessStep>);

impl Steps {
    pub fn add(&mut self, key: &str, label: &str, state: StepState, detail: impl Into<String>) {
        self.0.push(ReadinessStep { key: key.into(), label: label.into(), state, detail: detail.into() });
    }
}

/// Процент: done — 1, partial — 0.5, skip не считается; закрытая задача — 100.
pub fn percent(steps: &[ReadinessStep], finished: bool) -> u32 {
    if finished {
        return 100;
    }
    let counted: Vec<_> = steps.iter().filter(|s| s.state != StepState::Skip).collect();
    if counted.is_empty() {
        return 0;
    }
    let score: f64 = counted
        .iter()
        .map(|s| match s.state {
            StepState::Done => 1.0,
            StepState::Partial => 0.5,
            _ => 0.0,
        })
        .sum();
    // Math.round: половина вверх.
    (score / counted.len() as f64 * 100.0 + 0.5).floor() as u32
}

pub fn compute_readiness(input: ReadinessInput<'_>) -> Readiness {
    let ReadinessInput { stage, status_name, note, projects, branches } = input;
    let late = matches!(stage, Some(Stage::Deploy | Stage::Done));
    let reviewed = matches!(stage, Some(Stage::Review | Stage::Test)) || late;
    let by_status = status_name.map(|s| format!("по статусу Redmine «{s}»")).unwrap_or_default();
    let mut steps = Steps(Vec::new());

    // 1. Разбор
    match note {
        Some(n) if n.has_analysis => steps.add("analysis", "Разбор", StepState::Done, format!("Заметка «{}»", n.title)),
        Some(_) => steps.add("analysis", "Разбор", StepState::Partial, "Заметка есть, разбор не заполнен"),
        None => steps.add(
            "analysis",
            "Разбор",
            if reviewed { StepState::Skip } else { StepState::Todo },
            "Заметки в Obsidian нет",
        ),
    }

    // 2. Ветки
    let expected: Vec<&str> =
        projects.iter().filter(|p| p.source != ProjectSource::Guess && p.known).map(|p| p.name.as_str()).collect();
    let missing: Vec<String> =
        expected.iter().filter(|r| !branches.iter().any(|b| b.repo == **r)).map(|s| s.to_string()).collect();
    let branch_list = branches.iter().map(|b| format!("{}: {}", b.repo, b.branch)).collect::<Vec<_>>().join("; ");
    if branches.is_empty() {
        let guesses: Vec<&str> =
            projects.iter().filter(|p| p.source == ProjectSource::Guess).map(|p| p.name.as_str()).collect();
        if reviewed {
            steps.add("branches", "Ветки", StepState::Done, format!("Локально веток нет, {by_status}"));
        } else if !missing.is_empty() {
            steps.add("branches", "Ветки", StepState::Todo, format!("Нужны ветки в: {}", missing.join(", ")));
        } else if !guesses.is_empty() {
            steps.add("branches", "Ветки", StepState::Todo, format!("Проекты не определены, вероятно: {}", guesses.join(", ")));
        } else {
            steps.add("branches", "Ветки", StepState::Todo, "Проекты не определены");
        }
    } else if !missing.is_empty() {
        steps.add("branches", "Ветки", StepState::Partial, format!("{branch_list}. Нет ветки в: {}", missing.join(", ")));
    } else {
        steps.add("branches", "Ветки", StepState::Done, branch_list);
    }

    // 3–5. Код, коммит, пуш
    let per_branch = branches.iter().map(|b| format!("{}: {}", b.repo, describe_branch(b))).collect::<Vec<_>>().join("; ");
    if branches.is_empty() {
        for (key, label) in [("code", "Код"), ("commit", "Коммит"), ("push", "Пуш")] {
            steps.add(
                key,
                label,
                if reviewed { StepState::Done } else { StepState::Todo },
                if reviewed { by_status.clone() } else { "Нет веток".into() },
            );
        }
    } else {
        let code = share(branches, |b| b.ahead > 0 || b.dirty > 0 || b.merged);
        steps.add("code", "Код", if code == StepState::Todo && reviewed { StepState::Done } else { code }, per_branch.clone());

        let dirty: Vec<&BranchState> = branches.iter().filter(|b| b.dirty > 0).collect();
        let commit = share(branches, |b| (b.ahead > 0 || b.merged) && b.dirty == 0);
        let commit_detail = if !dirty.is_empty() {
            format!(
                "Не закоммичено: {}",
                dirty.iter().map(|b| format!("{} ({})", b.repo, files(b.dirty))).collect::<Vec<_>>().join(", ")
            )
        } else {
            per_branch.clone()
        };
        steps.add(
            "commit",
            "Коммит",
            if commit == StepState::Todo && reviewed && dirty.is_empty() { StepState::Done } else { commit },
            commit_detail,
        );

        let pushed = |b: &BranchState| b.merged || (b.on_remote && b.unpushed == Some(0) && b.ahead > 0);
        let not_pushed: Vec<&BranchState> = branches.iter().filter(|b| !pushed(b)).collect();
        let push = share(branches, |b| pushed(b));
        let push_detail = if !not_pushed.is_empty() {
            not_pushed
                .iter()
                .map(|b| {
                    if b.ahead == 0 {
                        format!("{}: нечего пушить", b.repo)
                    } else if !b.on_remote {
                        format!("{}: нет на origin", b.repo)
                    } else {
                        format!("{}: {} не запушено", b.repo, commits(b.unpushed.unwrap_or(0)))
                    }
                })
                .collect::<Vec<_>>()
                .join("; ")
        } else {
            "Всё на origin".into()
        };
        steps.add("push", "Пуш", push, push_detail);
    }

    // 6. MR
    let all_merged = !branches.is_empty() && branches.iter().all(|b| b.merged);
    if let Some(n) = note.filter(|n| !n.mr_links.is_empty()) {
        steps.add("review", "MR", StepState::Done, n.mr_links.join(" "));
    } else if reviewed {
        steps.add("review", "MR", StepState::Done, by_status.clone());
    } else if all_merged {
        steps.add("review", "MR", StepState::Done, "Ветки уже влиты");
    } else {
        steps.add("review", "MR", StepState::Todo, "Ссылки на MR в заметке нет");
    }

    // 7. Влито
    let merged = share(branches, |b| b.merged);
    if late && merged != StepState::Done {
        steps.add("merged", "Влито", StepState::Done, by_status.clone());
    } else {
        let detail = if branches.is_empty() {
            "Нет веток".to_string()
        } else {
            branches
                .iter()
                .map(|b| format!("{}: {}", b.repo, if b.merged { "влита" } else { "не влита" }))
                .collect::<Vec<_>>()
                .join("; ")
        };
        steps.add("merged", "Влито", merged, detail);
    }

    // 8. Закрыта
    match stage {
        Some(Stage::Done) => steps.add("closed", "Закрыта", StepState::Done, status_name.unwrap_or("")),
        Some(Stage::Deploy) => steps.add("closed", "Закрыта", StepState::Partial, "Ждёт деплоя"),
        _ => steps.add(
            "closed",
            "Закрыта",
            StepState::Todo,
            status_name.map(|s| format!("Сейчас «{s}»")).unwrap_or_else(|| "Задачи нет в Redmine".into()),
        ),
    }

    let steps = steps.0;
    let pct = percent(&steps, stage == Some(Stage::Done));

    let mut warnings: Vec<String> = note.map(|n| n.warnings.clone()).unwrap_or_default();
    if let Some(n) = note.filter(|n| !n.open_questions.is_empty()) {
        warnings.push(format!("Открытых вопросов: {}", n.open_questions.len()));
    }
    for b in branches {
        if !b.merged && b.behind > 30 {
            warnings.push(format!("{}: ветка отстаёт от {} на {}", b.repo, b.base, commits(b.behind)));
        }
    }
    if stage == Some(Stage::New) && branches.iter().any(|b| b.ahead > 0 || b.dirty > 0) {
        warnings.push("В Redmine задача ещё «Новая», а работа уже идёт".into());
    }

    let next = if stage == Some(Stage::Done) { None } else { next_action(&steps, note, stage, &missing, branches) };
    Readiness { steps, percent: pct, next, warnings }
}

fn next_action(
    steps: &[ReadinessStep],
    note: Option<&TaskNote>,
    stage: Option<Stage>,
    missing: &[String],
    branches: &[BranchState],
) -> Option<String> {
    let first = steps.iter().find(|s| s.state != StepState::Done && s.state != StepState::Skip)?;
    let s = match first.key.as_str() {
        "analysis" => {
            if note.is_some() {
                "Дописать разбор и план в заметке".to_string()
            } else {
                "Взять в работу: разбор, ветки и заметка в Obsidian".into()
            }
        }
        "branches" => {
            if missing.is_empty() {
                "Определить проекты и создать ветки".into()
            } else {
                format!("Создать ветки в: {}", missing.join(", "))
            }
        }
        "code" => "Реализовать задачу".into(),
        "commit" => {
            let dirty: Vec<&str> = branches.iter().filter(|b| b.dirty > 0).map(|b| b.repo.as_str()).collect();
            if dirty.is_empty() {
                "Закоммитить изменения".into()
            } else {
                format!("Закоммитить изменения в {}", dirty.join(", "))
            }
        }
        "push" => {
            let repos: Vec<&str> = branches
                .iter()
                .filter(|b| b.ahead > 0 && !b.merged && (!b.on_remote || b.unpushed.unwrap_or(0) != 0))
                .map(|b| b.repo.as_str())
                .collect();
            if repos.is_empty() {
                "Запушить ветки".into()
            } else {
                format!("Запушить ветки в {}", repos.join(", "))
            }
        }
        "review" => "Создать MR и перевести задачу в «Ожидает код-ревью»".into(),
        "merged" => {
            if stage == Some(Stage::Test) {
                "Дождаться тестирования и слияния".into()
            } else {
                "Дождаться ревью и слияния MR".into()
            }
        }
        "closed" => {
            if stage == Some(Stage::Deploy) {
                "Дождаться деплоя и закрыть задачу".into()
            } else {
                "Закрыть задачу в Redmine после проверки".into()
            }
        }
        _ => return None,
    };
    Some(s)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn branch(repo: &str, name: &str) -> BranchState {
        BranchState {
            repo: repo.into(),
            branch: name.into(),
            base: "origin/develop".into(),
            is_current: false,
            ahead: 0,
            behind: 0,
            dirty: 0,
            on_remote: false,
            unpushed: None,
            merged: false,
            last_commit: None,
        }
    }

    fn project(name: &str, source: ProjectSource) -> TaskProject {
        TaskProject { name: name.into(), source, known: true }
    }

    #[test]
    fn new_task_without_anything() {
        let r = compute_readiness(ReadinessInput { stage: Some(Stage::New), status_name: Some("Новая"), note: None, projects: &[], branches: &[] });
        assert_eq!(r.steps.len(), 8);
        assert_eq!(r.percent, 0);
        assert_eq!(r.next.as_deref(), Some("Взять в работу: разбор, ветки и заметка в Obsidian"));
        assert_eq!(r.steps[7].detail, "Сейчас «Новая»");
    }

    #[test]
    fn review_stage_counts_by_status() {
        let r = compute_readiness(ReadinessInput { stage: Some(Stage::Review), status_name: Some("Код-ревью"), note: None, projects: &[], branches: &[] });
        // Разбор пропущен, ветки/код/коммит/пуш/MR — по статусу.
        assert_eq!(r.steps[0].state, StepState::Skip);
        assert_eq!(r.steps[1].detail, "Локально веток нет, по статусу Redmine «Код-ревью»");
        // 5 done из 7 считаемых: 71%.
        assert_eq!(r.percent, 71);
        assert_eq!(r.next.as_deref(), Some("Дождаться ревью и слияния MR"));
    }

    #[test]
    fn dirty_branch_and_missing_repo() {
        let mut b = branch("client", "feat/1-x");
        b.ahead = 2;
        b.dirty = 3;
        b.is_current = true;
        b.behind = 31;
        let projects = [project("client", ProjectSource::Note), project("server", ProjectSource::Note)];
        let r = compute_readiness(ReadinessInput { stage: Some(Stage::New), status_name: Some("Новая"), note: None, projects: &projects, branches: &[b] });
        assert_eq!(r.steps[1].state, StepState::Partial);
        assert_eq!(r.steps[1].detail, "client: feat/1-x. Нет ветки в: server");
        assert_eq!(r.steps[2].detail, "client: 2 коммита, 3 файла не закоммичено, нет на origin");
        assert_eq!(r.steps[3].detail, "Не закоммичено: client (3 файла)");
        assert_eq!(r.steps[4].detail, "client: нет на origin");
        assert!(r.warnings.contains(&"client: ветка отстаёт от origin/develop на 31 коммит".to_string()));
        assert!(r.warnings.contains(&"В Redmine задача ещё «Новая», а работа уже идёт".to_string()));
    }

    #[test]
    fn done_is_hundred() {
        let r = compute_readiness(ReadinessInput { stage: Some(Stage::Done), status_name: Some("Закрыта"), note: None, projects: &[], branches: &[] });
        assert_eq!(r.percent, 100);
        assert_eq!(r.next, None);
    }
}
