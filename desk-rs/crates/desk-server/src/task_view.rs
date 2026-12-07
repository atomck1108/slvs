//! Задача своей доски одним видом везде: карточка доски, страница задач, подробности задачи,
//! куратор. Источник истины — доска (`board/`), плюс локальные факты: ветки из последнего снимка
//! git и PR из копии GitHub (`external.json`). Сеть и agtx здесь не участвуют.
//!
//! Процент — лучшая из оценок по доказательствам, и он не опускается ниже достигнутой вехи:
//! 1. список шагов агента или его «ПРОГРЕСС: N%» (лента сессии или транскрипт на диске);
//! 2. вехи git/PR: план → ветка → коммиты → PR → влито → закрыта (шаги [`steps`]);
//! 3. фаза доски — только когда больше ничего нет («примерно»).

use crate::task_progress::TaskProgress;
use crate::board::store::{BoardFile, Task};
use crate::readiness::{commits, files, percent, Steps};
use crate::types::{BranchState, GithubPr, Readiness, ReadinessStep, Stage, StepState};

/// Что известно о задаче, кроме доски.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Ветки задачи (последний снимок git).
    pub branches: Vec<BranchState>,
    /// PR задачи из копии GitHub.
    pub pr: Option<GithubPr>,
    /// У проекта есть GitHub.
    pub github: bool,
    /// Политика git `merge` (панель вливает ветку сама) и включён ли автопуть.
    pub merge: bool,
    pub auto: bool,
}

/// PR задачи в копии GitHub: по номеру, иначе по ветке.
pub fn pr_of(t: &Task, prs: &[GithubPr]) -> Option<GithubPr> {
    prs.iter()
        .find(|p| Some(p.number) == t.pr_number)
        .or_else(|| t.branch.as_deref().filter(|b| !b.is_empty()).and_then(|b| prs.iter().find(|p| p.branch == b)))
        .cloned()
}

pub fn stage(status: &str) -> Stage {
    match status {
        "backlog" => Stage::New,
        "review" => Stage::Review,
        "done" => Stage::Done,
        _ => Stage::Dev,
    }
}

pub fn phase_label(phase: &str) -> &str {
    match phase {
        "working" => "работает",
        "ready" => "фаза готова",
        "blocked" => "ждёт тебя",
        "idle" => "тишина",
        "exited" => "агент вышел",
        "queued" => "в очереди",
        other => other,
    }
}

/// «Running · агент вышел» — как на карточке.
pub fn status_label(t: &Task) -> String {
    let col = match t.status.as_str() {
        "backlog" => "Backlog",
        "planning" => "Planning",
        "running" => "Running",
        "review" => "Review",
        "done" => "Done",
        other => other,
    };
    let phase = t.phase_status.as_deref().filter(|_| t.status != "done").map(|p| format!(" · {}", phase_label(p))).unwrap_or_default();
    format!("{col}{phase}")
}

/// Ветка словами без «не запушено»: своя доска вливает локально, пушить ничего не нужно.
pub fn describe_local(b: &BranchState) -> String {
    if b.merged {
        return "влита".into();
    }
    let mut parts = vec![if b.ahead != 0 { commits(b.ahead) } else { "без коммитов".into() }];
    if b.dirty != 0 {
        parts.push(format!("{} не закоммичено", files(b.dirty)));
    }
    parts.join(", ")
}

fn merged(t: &Task, f: &Facts) -> bool {
    t.status == "done" || f.pr.as_ref().is_some_and(|p| p.state == "MERGED") || f.branches.iter().any(|b| b.merged)
}

/// Шаги Разбор → Ветка → Код → PR → Влито → Закрыта по колонке доски и локальным фактам.
pub fn steps(t: &Task, f: &Facts) -> Vec<ReadinessStep> {
    let mut s = Steps(Vec::new());
    let done = t.status == "done";
    let past = |list: &[&str]| list.contains(&t.status.as_str());
    let has_branch = t.branch.as_deref().is_some_and(|b| !b.is_empty()) || !f.branches.is_empty();
    let coded = f.branches.iter().any(|b| b.ahead > 0 || b.merged);

    if past(&["running", "review", "done"]) || coded {
        s.add("analysis", "Разбор", StepState::Done, "План — фаза Planning на доске");
    } else if t.status == "planning" {
        s.add("analysis", "Разбор", StepState::Partial, "Агент составляет план");
    } else {
        s.add("analysis", "Разбор", StepState::Todo, "Задача ещё не запускалась");
    }

    if has_branch {
        let list = if f.branches.is_empty() {
            t.branch.clone().unwrap_or_default()
        } else {
            f.branches.iter().map(|b| format!("{}: {}", b.repo, b.branch)).collect::<Vec<_>>().join("; ")
        };
        s.add("branch", "Ветка", StepState::Done, list);
    } else if done {
        s.add("branch", "Ветка", StepState::Skip, "Ветки нет");
    } else {
        s.add("branch", "Ветка", StepState::Todo, "Появится при первом запуске агента");
    }

    let per = f.branches.iter().map(|b| format!("{}: {}", b.repo, describe_local(b))).collect::<Vec<_>>().join("; ");
    if coded || past(&["review", "done"]) {
        s.add("code", "Код", StepState::Done, if per.is_empty() { "По колонке доски".to_string() } else { per });
    } else {
        let what = if t.status == "running" { "Агент пишет код" } else { "Изменений нет" };
        s.add("code", "Код", StepState::Todo, if per.is_empty() { what.to_string() } else { per });
    }

    if let Some(pr) = &f.pr {
        let state = if pr.state == "OPEN" && pr.is_draft { StepState::Partial } else { StepState::Done };
        let decision = pr.review_decision.as_ref().map(|r| format!(", {}", r.to_lowercase())).unwrap_or_default();
        s.add("review", "PR", state, format!("#{} {}{decision}", pr.number, pr.state.to_lowercase()));
    } else if let Some(n) = t.pr_number {
        s.add("review", "PR", StepState::Done, format!("#{n}"));
    } else if f.github {
        // Своя доска вливает ветку сама (`merge`) или владелец вливает руками (`ask`): PR не обязателен.
        let why = if f.merge { "Не нужен: панель вливает ветку сама" } else { "Не нужен: вливаешь вручную" };
        s.add("review", "PR", StepState::Skip, why);
    }

    let m = merged(t, f);
    s.add("merged", "Влито", if m { StepState::Done } else { StepState::Todo }, if m { "Влито" } else { "Ещё не влито" });
    s.add("closed", "Закрыта", if done { StepState::Done } else { StepState::Todo }, if done { "Готово" } else { "Открыта" });
    s.0
}

/// Нижняя граница процента по вехам: доля пройденных шагов, влитое — не меньше 95 %.
pub fn floor(t: &Task, f: &Facts, steps: &[ReadinessStep]) -> u8 {
    let done = t.status == "done";
    let mut p = percent(steps, done).min(100) as u8;
    if merged(t, f) && !done {
        p = p.max(95);
    }
    p
}

/// Поднять процент до вехи: агентская оценка остаётся, если она выше.
pub fn apply_floor(p: &mut TaskProgress, t: &Task, f: &Facts) {
    if t.status == "done" {
        p.percent = 100;
        p.approximate = false;
        return;
    }
    let fl = floor(t, f, &steps(t, f));
    if fl > p.percent {
        p.percent = fl;
        p.source = "git".into();
        p.approximate = false;
    }
}

/// Состояние автопути словами (только при `merge` и автопути).
pub fn auto_flow(t: &Task, f: &Facts) -> Option<String> {
    if !f.auto || !f.merge || t.status == "done" || t.frozen {
        return None;
    }
    let phase = t.phase_status.as_deref().unwrap_or("");
    Some(
        match (t.status.as_str(), phase) {
            ("backlog", _) => return None,
            (_, "blocked") => "ждёт тебя",
            // Остановленный агент — это «стоит: …» (`dormant`), не автопуть.
            (_, "exited" | "idle") => return None,
            (_, "queued") => "в очереди — стартует сама",
            ("review", "ready") => "проверена — вольётся сама",
            ("review", _) => "ждёт проверки — вольётся сама",
            _ => "идёт сама",
        }
        .to_string(),
    )
}

/// Что делать дальше — по доске и автопути, без ручных шагов, которые панель делает сама.
pub fn next(t: &Task, b: &BoardFile, f: &Facts) -> Option<String> {
    if t.status == "done" {
        return None;
    }
    if t.frozen {
        return Some("Заморожена — «Разморозить» на доске".into());
    }
    let phase = t.phase_status.as_deref().unwrap_or("");
    if phase == "blocked" {
        return Some("Ответить агенту: он ждёт тебя («Чат»)".into());
    }
    if !b.deps_done(t) {
        return Some("Ждёт зависимых задач — стартует сама".into());
    }
    if matches!(phase, "exited" | "idle") && t.status != "backlog" {
        return Some("Агент остановлен — «Вернуть в работу» или «Чат»".into());
    }
    let auto = f.auto && f.merge;
    let ready = phase == "ready";
    Some(
        match t.status.as_str() {
            "backlog" => if auto { "Запустить на доске — дальше задача пойдёт сама" } else { "Запустить на доске" },
            "planning" if auto => "Агент составляет план — дальше задача пойдёт сама",
            "planning" => if ready { "План готов — перевести в Running" } else { "Дождаться плана агента" },
            "running" if auto => "Агент пишет код — ревью и слияние пойдут сами",
            "running" => if ready { "Код готов — перевести в Review" } else { "Агент пишет код" },
            "review" if auto => "Ждёт проверки — вольётся сама",
            "review" if f.merge => "Проверить и «Влить и в Done»",
            "review" => "Посмотреть дифф и влить вручную",
            _ => "Готово",
        }
        .into(),
    )
}

/// Предупреждения карточки: ждёт ответа, остановлен, зависимости.
pub fn warnings(t: &Task, b: &BoardFile) -> Vec<String> {
    let mut w = Vec::new();
    if t.status == "done" {
        return w;
    }
    match t.phase_status.as_deref() {
        Some("blocked") => w.push(format!(
            "Агент ждёт ответа{}",
            t.blocked_reason.as_ref().filter(|r| !r.is_empty()).map(|r| format!(": {r}")).unwrap_or_default()
        )),
        Some("exited") if t.status != "backlog" => w.push("Агент остановлен: «Вернуть в работу» или «Чат» продолжат тот же разговор".into()),
        _ => {}
    }
    if !b.deps_done(t) {
        w.push("Ждёт зависимых задач".into());
    }
    w
}

/// Готовность задачи для страницы задач и подробностей: шаги по вехам, процент — доски.
pub fn readiness(t: &Task, b: &BoardFile, f: &Facts, percent: u8) -> Readiness {
    Readiness { steps: steps(t, f), percent: u32::from(percent), next: next(t, b, f), warnings: warnings(t, b) }
}

/// Факты всех задач доски проекта: ветки из последнего снимка git, PR из копии GitHub, политика.
pub fn facts_for(desk: &crate::desk::Desk, pid: &str, b: &BoardFile) -> std::collections::HashMap<String, Facts> {
    let ctx = crate::board::project_ctx(&desk.config(), pid);
    let github = ctx.as_ref().is_some_and(|c| c.work.github.is_some());
    let merge = ctx.as_ref().is_some_and(|c| c.git == crate::config::GitPolicy::Merge);
    let auto = ctx.as_ref().is_some_and(|c| crate::board::engine::auto_on(desk, c));
    let ext = if github { crate::work_sync::external_cached(&desk.work_sync, &desk.paths.data_dir, pid) } else { Default::default() };
    let mut branches = desk.work_sync.facts(pid);
    b.tasks
        .iter()
        .map(|t| {
            let f = Facts { branches: branches.remove(&t.id).unwrap_or_default(), pr: pr_of(t, &ext.prs), github, merge, auto };
            (t.id.clone(), f)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(status: &str, phase: &str) -> Task {
        Task { id: "a".into(), status: status.into(), phase_status: Some(phase.into()), branch: Some("task/a".into()), ..Task::default() }
    }

    #[test]
    fn auto_flow_instead_of_manual_steps() {
        let b = BoardFile::default();
        let auto = Facts { github: true, merge: true, auto: true, ..Facts::default() };
        let t = task("review", "working");
        assert_eq!(auto_flow(&t, &auto).as_deref(), Some("ждёт проверки — вольётся сама"));
        assert_eq!(next(&t, &b, &auto).as_deref(), Some("Ждёт проверки — вольётся сама"));
        // PR при своей доске не обязателен: шаг пропущен, а не «открыть PR».
        let st = steps(&t, &auto);
        assert_eq!(st.iter().find(|s| s.key == "review").map(|s| s.state), Some(StepState::Skip));
        // Без автопути — ручной шаг по политике git.
        let manual = Facts { auto: false, ..auto.clone() };
        assert_eq!(auto_flow(&t, &manual), None);
        assert_eq!(next(&t, &b, &manual).as_deref(), Some("Проверить и «Влить и в Done»"));
        // Остановленный агент — не автопуть; влитая ветка — не меньше 95 %.
        assert_eq!(auto_flow(&task("running", "exited"), &auto), None);
        let merged = Facts {
            branches: vec![BranchState { repo: "r".into(), branch: "task/a".into(), base: "origin/main".into(), is_current: false, ahead: 0, behind: 0, dirty: 0, on_remote: true, unpushed: None, merged: true, last_commit: None }],
            ..auto
        };
        let t = task("running", "working");
        assert!(floor(&t, &merged, &steps(&t, &merged)) >= 95);
    }
}
