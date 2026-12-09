use super::*;

// ---------- крючки очереди (`engine/`) ----------

/// Пересечения для задачи, которая занимает место (под замком проекта). `Override` пишется в
/// историю и куратору здесь.
pub fn check(desk: &Arc<Desk>, pid: &str, b: &BoardFile, t: &Task, phase: &str) -> Gate {
    let cfg = SchedConfig::for_project(desk, pid);
    let default_repo = super::project_ctx(&desk.config(), pid).and_then(|c| c.default_repo().map(|r| r.1.clone()));
    let g = gate(&cfg, b, t, phase, default_repo.as_deref(), &files_snapshot(), chrono::Utc::now());
    if let Gate::Override(w) = &g {
        desk.board.log(pid, &t.id, "sched", w);
        let (desk, pid, id, w) = (desk.clone(), pid.to_string(), t.id.clone(), w.clone());
        tokio::spawn(async move { super::session::curator_note(&desk, &pid, &id, &w, false).await });
    }
    g
}

/// Подсказка куратору при заведении задачи: такие же файлы уже правит активная задача — дописать
/// работу в неё (`send_to_task`), а не заводить вторую, которая встанет в очередь и пройдёт свои
/// Planning, ревью и ворота. `None` — пересечений нет.
pub fn related_hint(desk: &Desk, pid: &str, t: &Task) -> Option<String> {
    let cfg = SchedConfig::for_project(desk, pid);
    let default_repo = super::project_ctx(&desk.config(), pid).and_then(|c| c.default_repo().map(|r| r.1.clone()));
    let rel = related_active(&desk.board.get(pid), t, default_repo.as_deref(), &files_snapshot(), cfg.strictness);
    let first = rel.first()?;
    let nums = rel.iter().map(|(n, _)| format!("#{n}")).collect::<Vec<_>>().join(", ");
    Some(format!(
        "Overlaps active {nums} ({}). If this is related or small, add it to #{} with send_to_task and cancel/delete this one: a separate task waits in the queue and pays its own planning, review and gates.",
        first.1.join(", "),
        first.0
    ))
}

/// Задача встала в очередь: видимая причина и начало ожидания из-за пересечения.
pub fn on_queued(desk: &Arc<Desk>, pid: &str, t: &Task, phase: &str, gate: &Gate) {
    let wait = match gate {
        Gate::Hold(r) => Some(r.clone()),
        _ if phase == "running" && planned(t) => Some(PLAN_READY.to_string()),
        _ => None,
    };
    let held = matches!(gate, Gate::Hold(_));
    let newly = held && t.sched.held_since.is_none();
    let _ = desk.board.update_task(pid, &t.id, |x| {
        if phase != "planning" {
            x.sched.preplan = false;
        }
        if x.sched.wait != wait {
            x.sched.wait = wait;
        }
        if newly {
            x.sched.held_since = Some(store::now());
        }
    });
    if phase == "planning" && matches!(gate, Gate::Go) && preplan_free(desk, pid) {
        // Встала в очередь на Planning, а места заняты — может, есть слот предпланирования.
        let (desk, pid) = (desk.clone(), pid.to_string());
        tokio::spawn(async move { super::engine::schedule(&desk, &pid).await });
    }
    if newly {
        // Никто не позовёт очередь — проверить ещё раз, когда выйдет предел ожидания.
        let max = SchedConfig::for_project(desk, pid).max_wait;
        let (desk, pid) = (desk.clone(), pid.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(max + Duration::from_secs(1)).await;
            super::engine::schedule(&desk, &pid).await;
        });
    }
}

/// Предпланирование включено и у него есть свободный слот.
fn preplan_free(desk: &Desk, pid: &str) -> bool {
    let slots = SchedConfig::for_project(desk, pid).preplan_slots;
    slots > 0 && preplan_used(&desk.board.get(pid)) < slots
}

/// План задачи уже есть (Planning был).
fn planned(t: &Task) -> bool {
    t.sched.preplan || t.history.iter().any(|h| h.kind == "phase" && h.text == "planning")
}

/// Место занято: причина ожидания снята, Running — пути задачи держат очередь.
pub fn on_reserved(t: &mut Task, phase: &str) {
    t.sched.wait = None;
    t.sched.held_since = None;
    t.sched.preplan = false;
    if matches!(phase, "running" | "resume" | "review") {
        t.sched.started = true;
    }
}

/// Следующая задача очереди, которую можно запустить: по важности и порядку, без тех, кого держит
/// пересечение (им — причина ожидания).
pub fn next_startable(desk: &Arc<Desk>, pid: &str, b: &BoardFile) -> Option<Task> {
    let mut list: Vec<&Task> = b.tasks.iter().filter(|t| waiting(b, t)).collect();
    list.sort_by_key(|t| BoardFile::queue_key(t));
    for t in list {
        let phase = t.pending_phase.clone().unwrap_or_default();
        match check(desk, pid, b, t, &phase) {
            g @ Gate::Hold(_) => on_queued(desk, pid, t, &phase, &g),
            _ => return Some(t.clone()),
        }
    }
    None
}

/// Пропустить Planning по размеру: `(status, phase)` перехода из Backlog в Planning → в Running.
pub fn skip_planning<'a>(desk: &Desk, pid: &str, t: &Task, status: &'a str, phase: Option<&'a str>) -> (&'a str, Option<&'a str>) {
    if status != "planning" || t.status != "backlog" {
        return (status, phase);
    }
    let size = size_of(t).unwrap_or_else(|| estimate_size(&t.title, &t.description).to_string());
    let cfg = SchedConfig::for_project(desk, pid);
    let checks = !super::quality::QualityConfig::for_project(desk, pid).checks.is_empty();
    if !cfg.skips(&size, checks) {
        return (status, phase);
    }
    let _ = desk.board.update_task(pid, &t.id, |x| {
        x.sched.skipped_planning = true;
        x.size.get_or_insert(size.clone());
    });
    if t.size.is_none() {
        // Planning не будет — размер (оценку) фиксируем сразу: по нему итоги задач размера.
        desk.board.metrics.set_size(pid, &t.id, &size);
    }
    desk.board.log(pid, &t.id, "sched", &format!("размер {size}: Planning пропущен — сразу Running (план на ходу)"));
    ("running", Some("running"))
}

/// Добавка к сообщению фазы: Planning — перечислить touches; Running без Planning — план на ходу.
pub fn phase_note(t: &Task, phase: &str) -> Option<String> {
    match phase {
        "planning" => Some(
            "List the files the task will change: the touches parameter of plan_set (paths or globs, e.g. [\"src/board/engine.rs\", \"web/src/components/*.tsx\"]) or a line «touches: a, b» at the end of the reply. The queue uses them to avoid running tasks with shared files in parallel."
                .into(),
        ),
        "running" if t.sched.skipped_planning && !planned(t) => {
            let accept = if t.acceptance.trim().is_empty() {
                "No acceptance criteria: state them first (goal in plan_set or in the reply: «готово, когда…», verifiable, item by item) — review and quality gates will use them.".to_string()
            } else {
                format!("Acceptance criteria (review and quality gates use them):\n{}", t.acceptance.trim())
            };
            Some(format!(
                "The task is small ({}): there was no separate Planning phase — plan on the go. Briefly study what is needed, record 1–3 directions in plan_set with touches (files you will change) and get to work. {accept}",
                t.size.as_deref().unwrap_or("S")
            ))
        }
        _ => None,
    }
}

/// Ответ Planning: «touches: …», если план их не дал.
pub fn on_planning_report(desk: &Desk, pid: &str, id: &str, report: &str) {
    let Ok(t) = desk.board.task(pid, id) else { return };
    if t.sched.preplan {
        // Ход предпланирования закончен: дальше задача — в обычной очереди.
        let _ = desk.board.update_task(pid, id, |t| t.sched.preplan = false);
    }
    if !t.sched.touches.is_empty() {
        return;
    }
    let found = touches_from_report(report);
    if !found.is_empty() {
        let note = format!("touches из ответа: {}", found.join(", "));
        let _ = desk.board.update_task(pid, id, |t| t.sched.touches = found);
        desk.board.log(pid, id, "plan", &note);
    }
}

/// Инструменты MCP: `touches` в `plan_set` агента задачи.
pub fn on_tool(desk: &Desk, caller: &Caller, name: &str, a: &Value) {
    let Role::Task(id) = &caller.role else { return };
    if name != "plan_set" {
        return;
    }
    let Some(v) = a.get("touches") else { return };
    let touches = parse_touches(v);
    let note = format!("touches: {}", if touches.is_empty() { "—".into() } else { touches.join(", ") });
    if desk.board.update_task(&caller.project, id, |t| t.sched.touches = touches).is_ok() {
        desk.board.log(&caller.project, id, "plan", &note);
    }
}

// ---------- предпланирование ----------

/// Бюджет задачи позволяет ход. Бюджеты задач ведёт модуль цены; пока его нет — да.
fn budget_ok(_desk: &Desk, _pid: &str, _t: &Task) -> bool {
    true
}

/// Модель агента задачи доступна сейчас (`failover.rs`).
async fn model_ok(desk: &Arc<Desk>, pid: &str, t: &Task) -> bool {
    let own = desk.task_models.project(pid).tasks.get(&t.id).cloned().filter(|m| !m.is_empty() && m != crate::task_models::AUTO);
    let model = t.failover_model.clone().or(t.retry_model.clone()).or(own).or(t.launched_model.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| desk.config().board.default_model.clone());
    let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
    desk.failover.unavailable_now(&*env, Some(&model), crate::failover::Role::Task).await.is_none()
}

/// Задачи, которым можно планировать заранее (без замка: проверки модели асинхронные).
pub async fn preplan_candidates(desk: &Arc<Desk>, pid: &str) -> Vec<String> {
    let cfg = SchedConfig::for_project(desk, pid);
    if cfg.preplan_slots == 0 || desk.board.memory.get(pid, &super::memory::Agent::Curator).auto.paused {
        return vec![];
    }
    let b = desk.board.get(pid);
    if running_used(&b) < SchedConfig::limit(desk, pid) || preplan_used(&b) >= cfg.preplan_slots {
        return vec![];
    }
    let mut out = Vec::new();
    for t in b.tasks.iter().filter(|t| waiting(&b, t) && t.pending_phase.as_deref() == Some("planning") && t.status == "planning") {
        if budget_ok(desk, pid, t) && model_ok(desk, pid, t).await {
            out.push(t.id.clone());
        }
    }
    out
}

/// Занять слоты предпланирования (под замком проекта): только пока обычные места заняты.
pub fn reserve_preplan(desk: &Arc<Desk>, pid: &str, candidates: &[String]) -> Vec<String> {
    if candidates.is_empty() {
        return vec![];
    }
    let cfg = SchedConfig::for_project(desk, pid);
    let b = desk.board.get(pid);
    if running_used(&b) < SchedConfig::limit(desk, pid) {
        return vec![];
    }
    let free = cfg.preplan_slots.saturating_sub(preplan_used(&b));
    let mut list: Vec<&Task> = b.tasks.iter().filter(|t| candidates.contains(&t.id) && waiting(&b, t) && t.pending_phase.as_deref() == Some("planning")).collect();
    list.sort_by_key(|t| BoardFile::queue_key(t));
    let mut out = Vec::new();
    for t in list.into_iter().take(free) {
        let ok = desk.board.update_task(pid, &t.id, |t| {
            t.pending_phase = None;
            t.phase_status = Some("working".into());
            t.phase_at = Some(store::now());
            t.blocked_reason = None;
            t.sched.wait = None;
            t.sched.preplan = true;
        });
        if ok.is_ok() {
            desk.board.log(pid, &t.id, "queue", "planning: предпланирование (сверх maxParallel, пока места Running заняты)");
            out.push(t.id.clone());
        }
    }
    out
}
