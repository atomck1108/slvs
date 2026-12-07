use super::*;

// ---------- доска, список задач, страница ----------

/// Поля карточки (`GET /board`).
pub fn annotate(tv: &mut Value, t: &Task) {
    let s = &t.sched;
    // `size` кладёт `budget::annotate`; оценка панели — пока своего размера нет.
    tv["sizeEst"] = json!(s.size_est.as_ref().filter(|_| t.size.is_none()));
    tv["touches"] = json!(s.touches);
    tv["skippedPlanning"] = json!(s.skipped_planning);
    tv["prePlan"] = json!(s.preplan && t.phase_status.as_deref() == Some("working"));
    tv["waitReason"] = json!(s.wait.as_ref().filter(|_| t.phase_status.as_deref() == Some("queued")));
}

/// Поля `list_tasks` куратора: размер, пути, причина ожидания и с кем пересекается.
pub fn summary(v: &mut Value, t: &Task) {
    v["size"] = json!(size_of(t));
    if !t.sched.touches.is_empty() || !t.sched.touched.is_empty() {
        v["touches"] = json!(estimate(t).into_iter().take(12).collect::<Vec<_>>());
    }
    if let Some(w) = t.sched.wait.as_ref().filter(|_| t.phase_status.as_deref() == Some("queued")) {
        v["wait"] = json!(w);
    }
    if t.sched.preplan && t.phase_status.as_deref() == Some("working") {
        v["pre_plan"] = json!(true);
    }
}

/// Итоги задач по размеру и пропуску Planning — сравнить, как идут S без плана.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeRow {
    pub size: String,
    pub skipped_planning: bool,
    pub tasks: u64,
    pub done: u64,
    pub finished: u64,
    pub success_rate: Option<f64>,
    pub avg_returns: f64,
    pub avg_cost: Option<f64>,
    pub avg_minutes: Option<f64>,
}

pub fn size_stats(desk: &Desk, pid: &str) -> Vec<SizeRow> {
    let b = desk.board.get(pid);
    let mut acc: BTreeMap<(String, bool), (SizeRow, f64, f64, u64)> = BTreeMap::new();
    for t in &b.tasks {
        let Some(size) = t.size.clone() else { continue };
        let m = desk.board.metrics.task_stats(pid, &t.id);
        let e = acc.entry((size.clone(), t.sched.skipped_planning)).or_insert_with(|| (SizeRow { size, skipped_planning: t.sched.skipped_planning, ..SizeRow::default() }, 0.0, 0.0, 0));
        e.0.tasks += 1;
        let done = m.outcome.as_deref() == Some("done") || t.status == "done";
        if done || m.outcome.is_some() {
            e.0.finished += 1;
        }
        if done {
            e.0.done += 1;
            e.2 += m.phase_ms.values().sum::<u64>() as f64 / 60_000.0;
            e.3 += 1;
        }
        e.0.avg_returns += (m.returns.total() as f64).max(t.review_rounds as f64);
        e.1 += m.tokens.cost;
    }
    acc.into_values()
        .map(|(mut r, cost, minutes, timed)| {
            let n = r.tasks.max(1) as f64;
            r.avg_returns /= n;
            r.avg_cost = (cost > 0.0).then(|| cost / n);
            r.avg_minutes = (timed > 0 && minutes > 0.0).then(|| minutes / timed as f64);
            r.success_rate = (r.finished > 0).then(|| r.done as f64 / r.finished as f64);
            r
        })
        .collect()
}

/// `GET /api/p/:pid/board/schedule` — действующие настройки, итоги по размеру, кто ждёт.
async fn route_get(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    let cfg = SchedConfig::for_project(&desk, &pid);
    let checks = !super::quality::QualityConfig::for_project(&desk, &pid).checks.is_empty();
    let b = desk.board.get(&pid);
    let waiting: Vec<Value> = b.tasks.iter().filter(|t| t.phase_status.as_deref() == Some("queued") && t.sched.wait.is_some()).map(|t| json!({ "id": t.id, "number": t.number, "title": t.title, "wait": t.sched.wait })).collect();
    let skip_active: Vec<&String> = cfg.skip_planning_for.iter().filter(|s| cfg.skips(s, checks)).collect();
    Ok(Json(json!({
        "avoidOverlap": cfg.avoid_overlap,
        "overlapStrictness": if cfg.strictness == Strictness::Dir { "dir" } else { "file" },
        "maxWaitMinutes": cfg.max_wait.as_secs() / 60,
        "skipPlanningFor": cfg.skip_planning_for,
        "skipExplicit": cfg.skip_explicit,
        "skipActive": skip_active,
        "gateHasChecks": checks,
        "prePlanSlots": cfg.preplan_slots,
        "maxParallel": SchedConfig::limit(&desk, &pid),
        "maxParallelOwn": cfg.max_parallel,
        "maxParallelDefault": desk.config().board.max_parallel,
        "sizes": size_stats(&desk, &pid),
        "waiting": waiting,
    }))
    .into_response())
}

/// `GET /api/p/:pid/board/tasks/:id/schedule` — планирование задачи для её страницы.
async fn route_task(State(desk): State<AppState>, UrlPath((pid, id)): UrlPath<(String, String)>) -> Result<Response, ApiError> {
    let t = desk.board.task(&pid, &id).map_err(|e| ApiError::new(404, format!("{e:#}")))?;
    let queued = t.phase_status.as_deref() == Some("queued");
    Ok(Json(json!({
        "id": t.id, "size": t.size, "sizeEst": t.sched.size_est.as_ref().filter(|_| t.size.is_none()), "touches": t.sched.touches, "touched": t.sched.touched,
        "skippedPlanning": t.sched.skipped_planning, "prePlan": t.sched.preplan && t.phase_status.as_deref() == Some("working"),
        "waitReason": t.sched.wait.as_ref().filter(|_| queued),
    }))
    .into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/p/{pid}/board/schedule", get(route_get))
        .route("/api/p/{pid}/board/tasks/{id}/schedule", get(route_task))
}
