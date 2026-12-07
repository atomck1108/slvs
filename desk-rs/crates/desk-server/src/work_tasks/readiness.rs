use super::*;

pub fn work_readiness(d: &Draft, stage: Stage, branches: &[BranchState], has_github: bool) -> Readiness {
    let mut steps = Steps(Vec::new());
    let finished = stage == Stage::Done;
    let agtx_past = |s: &[&str]| d.agtx.as_ref().is_some_and(|a| s.contains(&a.status.as_str()));
    let bug_fixed = d.bug.as_ref().is_some_and(|b| !b.commit.trim().is_empty());

    match &d.note {
        Some(n) if n.note.has_analysis => steps.add("analysis", "Разбор", StepState::Done, format!("Заметка «{}»", n.note.title)),
        _ if agtx_past(&["running", "review", "done"]) => steps.add("analysis", "Разбор", StepState::Done, "План сделан на доске agtx"),
        Some(_) => steps.add("analysis", "Разбор", StepState::Partial, "Заметка есть, разбор не заполнен"),
        None => steps.add(
            "analysis",
            "Разбор",
            if finished || bug_fixed { StepState::Skip } else { StepState::Todo },
            "Ни заметки, ни плана на доске",
        ),
    }

    if !branches.is_empty() {
        let list = branches.iter().map(|b| format!("{}: {}", b.repo, b.branch)).collect::<Vec<_>>().join("; ");
        steps.add("branch", "Ветка", StepState::Done, list);
    } else if finished || bug_fixed {
        steps.add("branch", "Ветка", StepState::Skip, "Ветки уже нет");
    } else {
        steps.add(
            "branch",
            "Ветка",
            StepState::Todo,
            if d.agtx.is_some() { "Появится, когда задача уйдёт в работу на доске" } else { "Ветки нет" },
        );
    }

    let per = branches.iter().map(|b| format!("{}: {}", b.repo, describe_branch(b))).collect::<Vec<_>>().join("; ");
    let coded = branches.iter().any(|b| b.ahead > 0 || b.dirty > 0 || b.merged);
    if coded || finished || bug_fixed || agtx_past(&["review", "done"]) {
        steps.add("code", "Код", StepState::Done, if per.is_empty() { "По статусу задачи".to_string() } else { per });
    } else {
        steps.add("code", "Код", StepState::Todo, if per.is_empty() { "Изменений нет".to_string() } else { per });
    }

    if has_github {
        if let Some(pr) = &d.pr {
            let state = if pr.state == "OPEN" && pr.is_draft { StepState::Partial } else { StepState::Done };
            let decision = pr.review_decision.as_ref().map(|r| format!(", {}", r.to_lowercase())).unwrap_or_default();
            steps.add("review", "PR", state, format!("#{} {}{decision}", pr.number, pr.state.to_lowercase()));
        } else if agtx_past(&["review", "done"]) {
            steps.add("review", "Ревью", StepState::Done, "Ревью на доске agtx");
        } else {
            steps.add("review", "PR", if finished { StepState::Skip } else { StepState::Todo }, "PR нет");
        }
    }

    let merged = d.pr.as_ref().is_some_and(|p| p.state == "MERGED") || agtx_past(&["done"]) || branches.iter().any(|b| b.merged) || bug_fixed;
    let merged_detail = if bug_fixed {
        format!("Коммит {}", d.bug.as_ref().map(|b| b.commit.as_str()).unwrap_or(""))
    } else if merged {
        "Влито".into()
    } else {
        "Ещё не влито".into()
    };
    steps.add("merged", "Влито", if merged { StepState::Done } else { StepState::Todo }, merged_detail);
    steps.add(
        "closed",
        "Закрыта",
        match stage {
            Stage::Done => StepState::Done,
            Stage::Test => StepState::Partial,
            _ => StepState::Todo,
        },
        if finished { "Готово" } else { "Открыта" },
    );

    let steps = steps.0;
    let pct = percent(&steps, finished);
    let mut warnings: Vec<String> = d.note.as_ref().map(|n| n.note.warnings.clone()).unwrap_or_default();
    if let Some(n) = d.note.as_ref().filter(|n| !n.note.open_questions.is_empty()) {
        warnings.push(format!("Открытых вопросов: {}", n.note.open_questions.len()));
    }
    if let Some(a) = &d.agtx {
        match a.phase_status.as_deref() {
            Some("blocked") => warnings.push(format!(
                "Агент ждёт ответа{}",
                a.blocked_reason.as_ref().filter(|r| !r.is_empty()).map(|r| format!(": {r}")).unwrap_or_default()
            )),
            Some("exited") => warnings.push("Окно агента закрылось".into()),
            _ => {}
        }
        if let Some(e) = a.escalation.as_ref().filter(|e| !e.is_empty()) {
            warnings.push(format!("Эскалация: {e}"));
        }
        if !a.deps_satisfied {
            warnings.push("Ждёт зависимых задач".into());
        }
    }
    let first = steps.iter().find(|s| s.state != StepState::Done && s.state != StepState::Skip);
    let next = first.filter(|_| !finished).map(|f| next_for(&f.key, d));
    Readiness { steps, percent: pct, next, warnings }
}

fn next_for(step: &str, d: &Draft) -> String {
    if let Some(a) = &d.agtx {
        if a.phase_status.as_deref() == Some("blocked") {
            return "Ответить агенту: он ждёт тебя".into();
        }
        let ready = a.phase_status.as_deref() == Some("ready");
        return match a.status.as_str() {
            "backlog" => "Запустить на доске: research или planning".into(),
            "planning" => if ready { "План готов — перевести в Running" } else { "Дождаться плана агента" }.into(),
            "running" => if ready { "Код готов — перевести в Review" } else { "Агент пишет код" }.into(),
            "review" => "Проверить ревью и влить (Done + merge)".into(),
            _ => "Готово".into(),
        };
    }
    match step {
        "analysis" => if d.note.is_some() { "Дописать разбор в заметке" } else { "Разобрать задачу и завести заметку" }.into(),
        "branch" => "Создать ветку и начать работу".into(),
        "code" => "Реализовать".into(),
        "review" => "Открыть PR".into(),
        "merged" => if d.bug.is_some() { "Починить и записать коммит в реестр" } else { "Влить PR" }.into(),
        _ => "Закрыть задачу".into(),
    }
}
