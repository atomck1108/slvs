//! Вид доски: настройки колонок, задачи в форме agtx, `GET /board`, прогресс.

use super::*;

/// Настройки колонок доски (скрытые, автоскрытие пустых, этапы отметками).
pub fn set_settings(desk: &Desk, pid: &str, v: &Value) -> anyhow::Result<store::BoardSettings> {
    let mut cur = desk.board.get(pid).settings.clone();
    if let Some(h) = v.get("hiddenColumns").and_then(Value::as_array) {
        let mut cols: Vec<String> = Vec::new();
        for c in h.iter().filter_map(Value::as_str) {
            if !store::COLUMN_KEYS.contains(&c) {
                bail!("Нет колонки {c}");
            }
            if !cols.iter().any(|x| x == c) {
                cols.push(c.to_string());
            }
        }
        cur.hidden_columns = cols;
    }
    if let Some(b) = v.get("autoHideEmpty").and_then(Value::as_bool) {
        cur.auto_hide_empty = b;
    }
    if let Some(b) = v.get("mergePhases").and_then(Value::as_bool) {
        cur.merge_phases = b;
    }
    if let Some(b) = v.get("compact").and_then(Value::as_bool) {
        cur.compact = b;
    }
    let next = cur.clone();
    desk.board.update(pid, |b| b.settings = next)?;
    changed(desk, pid);
    Ok(cur)
}

/// Задача в форме agtx (для фронта и маршрутизатора).
pub fn to_agtx(b: &store::BoardFile, t: &Task) -> AgtxTask {
    agtx_of(t, b.deps_done(t))
}

/// `to_agtx` с уже посчитанной готовностью зависимостей.
fn agtx_of(t: &Task, deps_satisfied: bool) -> AgtxTask {
    let age = t.phase_at.as_deref().and_then(|a| chrono::DateTime::parse_from_rfc3339(a).ok()).map(|a| (chrono::Utc::now() - a.with_timezone(&chrono::Utc)).num_seconds().max(0) as f64);
    let description = crate::uploads::with_attachments_block(&t.description, &t.attachments);
    AgtxTask {
        id: t.id.clone(),
        title: t.title.clone(),
        description: Some(description).filter(|d| !d.is_empty()),
        status: t.status.clone(),
        agent: Some("claude".into()),
        phase_status: t.phase_status.clone(),
        phase_age_secs: age,
        agent_state: None,
        blocked_reason: t.blocked_reason.clone(),
        branch: t.branch.clone(),
        pr_number: t.pr_number,
        pr_url: t.pr_url.clone(),
        worktree_path: t.worktree.clone(),
        deps_satisfied,
        referenced_tasks: t.deps.clone(),
        escalation: None,
        updated_at: Some(t.updated_at.clone()),
        ..AgtxTask::default()
    }
}

/// Доска без моделей (задачи проекта, `work_tasks.rs`).
pub fn board_state(desk: &Desk, pid: &str) -> BoardState {
    desk.board.with(pid, |b| state_of(b, &b.index()))
}

fn state_of(b: &store::BoardFile, idx: &std::collections::HashMap<&str, &Task>) -> BoardState {
    BoardState {
        registered: true,
        connected: true,
        tasks: b.tasks.iter().map(|t| agtx_of(t, store::BoardFile::deps_done_in(idx, t))).collect(),
        error: None,
        models: None,
    }
}

/// `GET /board` своей доски: та же форма, что у agtx, плюс поля своей доски.
pub async fn board_json(desk: &Arc<Desk>, pid: &str) -> anyhow::Result<Value> {
    let ctx = ctx(desk, pid)?;
    // Одна копия доски на весь ответ (дальше — ожидание, замок держать нельзя).
    let b = desk.board.get(pid);
    let idx = b.index();
    let mut state = state_of(&b, &idx);
    let stopped = desk.claude_stop.stopped_until().await.is_some();
    // Отметка «запущен на…» у своей доски — в задаче, не в файлах обёртки agtx.
    desk.task_models.annotate(pid, &mut state, stopped);
    if let Some(m) = state.models.as_mut() {
        m.effort = Some(super::super::session::effort::board_level(desk).to_string());
    }
    // Без своей модели и без выбора доски агент идёт на модели доски по умолчанию (opus), а не
    // «как у Claude Code»: её и показываем.
    let def = desk.config().board.default_model.clone();
    for (at, t) in state.tasks.iter_mut().zip(&b.tasks) {
        at.launched_model = t.launched_model.clone();
        at.failover_reason = t.failover_reason.clone();
        at.effort = t.effort.clone();
        at.effort_note = t.effort_note.clone();
        at.failover_pause = t.failover_pause.clone();
        let explicit_auto = at.model_override.as_deref() == Some(crate::task_models::AUTO);
        if at.model.is_none() || (at.model_source.as_deref() == Some("router") && !explicit_auto) {
            at.model = Some(def.clone());
            at.model_source = Some("project".into());
        }
    }
    if let Some(m) = state.models.as_mut() {
        if m.default_model.is_none() && !m.router_on {
            m.default_model = Some(def.clone());
        }
        m.effective_default = m.effective_default.clone().or(Some(def));
    }
    let mut v = serde_json::to_value(&state)?;
    let curator = &b.curator;
    v["engine"] = json!("native");
    v["gitPolicy"] = json!(match ctx.git {
        GitPolicy::Merge => "merge",
        GitPolicy::Ask => "ask",
    });
    v["maxParallel"] = json!(super::super::schedule::SchedConfig::limit(desk, pid));
    v["prePlanSlots"] = json!(super::super::schedule::SchedConfig::for_project(desk, pid).preplan_slots);
    // Полоса репозиториев и чипы карточек — в той же форме, что у сводной доски agtx.
    let active = |t: &Task| matches!(t.status.as_str(), "planning" | "running" | "review");
    v["repos"] = json!(ctx
        .repos
        .iter()
        .map(|(n, p)| {
            let mine: Vec<&Task> = b.tasks.iter().filter(|t| t.repo_name.as_deref() == Some(n.as_str()) || (t.repo.is_none() && ctx.repos.len() == 1)).collect();
            json!({ "repo": n, "path": p, "registered": true, "connected": true, "owned": false, "attachCommand": null, "error": null,
                    "tasks": mine.len(), "active": mine.iter().filter(|t| active(t)).count(), "wanted": true, "watchdog": null })
        })
        .collect::<Vec<_>>());
    // Проект с Redmine: на карточках — номер и ссылка Redmine.
    if ctx.work.redmine {
        let cfg = desk.config();
        let base = cfg.redmine_url.trim_end_matches('/');
        let cards: serde_json::Map<String, Value> = b
            .tasks
            .iter()
            .map(|t| {
                let vectors: Vec<String> = Vec::new();
                (t.id.clone(), json!({ "repo": t.repo_name.clone().unwrap_or_else(|| "—".into()), "redmine": t.redmine, "redmineUrl": t.redmine.map(|n| format!("{base}/issues/{n}")), "vectors": vectors }))
            })
            .collect();
        v["cards"] = Value::Object(cards);
        v["tuiPolicy"] = json!("active");
        v["redmineComments"] = json!(false);
    }
    v["curator"] = json!({
        "sessionId": alive(desk, curator.session_id.as_deref()).map(|s| s.id),
        "sdkSessionId": curator.sdk_session_id,
        "inbox": curator.inbox.len(),
    });
    v["instructions"] = json!(desk.board.instructions(pid));
    let spent = super::super::budget::spent_map(desk, pid, &b);
    let peers = b.peers_all();
    if let Some(tasks) = v["tasks"].as_array_mut() {
        for (tv, t) in tasks.iter_mut().zip(&b.tasks) {
            tv["sessionId"] = json!(alive(desk, t.session_id.as_deref()).map(|s| s.id));
            tv["hasSession"] = json!(t.sdk_session_id.is_some() || t.session_id.is_some());
            tv["repo"] = json!(t.repo_name);
            tv["redmine"] = json!(t.redmine);
            tv["pendingPhase"] = json!(t.pending_phase);
            tv["lastReport"] = json!(t.last_report);
            tv["source"] = json!(t.source);
            tv["readonly"] = json!(t.agtx.is_some());
            tv["peers"] = json!(peers.get(t.id.as_str()).cloned().unwrap_or_default());
            tv["priority"] = json!(t.priority.as_str());
            tv["order"] = json!(t.order);
            tv["frozen"] = json!(t.frozen);
            tv["curator"] = json!(t.curator);
            tv["dormant"] = json!(store::BoardFile::dormant_in(&idx, t));
            tv["number"] = json!(t.number);
            tv["agtxRef"] = json!(t.agtx_ref);
            tv["sdkSessionId"] = json!(t.sdk_session_id);
            tv["planLine"] = json!(super::super::memory::card_line(desk, pid, &t.id));
            super::super::quality::annotate(tv, t);
            super::super::budget::annotate(tv, t, &spent);
            super::super::schedule::annotate(tv, t);
        }
        // Карточки в порядке колонки: живые выше стоящих, дальше важность, ручной порядок, возраст.
        let rank: std::collections::HashMap<&str, usize> = b.sorted().iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
        tasks.sort_by_key(|tv| tv["id"].as_str().and_then(|id| rank.get(id).copied()).unwrap_or(usize::MAX));
    }
    v["settings"] = serde_json::to_value(&b.settings)?;
    v["priorities"] = json!(Priority::ALL.iter().map(|p| p.as_str()).collect::<Vec<_>>());
    Ok(v)
}

/// Прогресс задач — одна функция для карточки доски, страницы задач и подробностей
/// (`task_view.rs`): лента сессии агента, иначе его транскрипт на диске (задачи из agtx, после
/// перезапуска), и не ниже вех git/PR из локальной копии; фаза — только когда больше ничего нет.
pub fn progress(desk: &Desk, pid: &str) -> BTreeMap<String, TaskProgress> {
    let b = desk.board.get(pid);
    let now = chrono::Utc::now();
    let mut facts = crate::task_view::facts_for(desk, pid, &b);
    let disk = desk.work_sync.disk.get(pid);
    let tracks = desk.board.tracks.lock().unwrap();
    b.tasks
        .iter()
        .map(|t| {
            let mut p = match tracks.get(&(pid.to_string(), t.id.clone())) {
                Some(tr) => tr.progress(t, now),
                None => super::super::progress::bare(t, now),
            };
            // Ленты нет (или в ней нет шагов) — шаги и оценка агента из транскрипта на диске.
            if let Some(dp) = disk.get(&t.id).filter(|d| d.source != "phase" || d.self_estimate.is_some()) {
                if p.source == "phase" && dp.source != "phase" {
                    p.items = dp.items.clone();
                    p.step = dp.step.clone();
                    p.current = dp.current.clone();
                    p.source = dp.source.clone();
                    p.approximate = dp.approximate;
                    p.percent = p.percent.max(dp.percent);
                }
                if p.self_estimate.is_none() {
                    p.self_estimate = dp.self_estimate.clone();
                }
            }
            // План агента (направления, `memory.rs`): доля сделанных пунктов — тоже доказательство.
            // Память Done-задач не нужна: план их не двигает.
            if t.status != "done" {
                desk.board.memory.with(pid, &super::super::memory::Agent::Task(t.id.clone()), |m| {
                    let plan = &m.plan;
                    let counted = plan.counted();
                    if counted.is_empty() {
                        return;
                    }
                    let done = counted.iter().filter(|s| s.status == "done").count();
                    let pct = (done * 100 / counted.len()).min(99) as u8;
                    if p.source == "phase" || pct > p.percent {
                        p.items = counted
                            .iter()
                            .map(|s| crate::task_progress::ProgressItem {
                                text: s.text.clone(),
                                status: match s.status.as_str() {
                                    "done" => "completed",
                                    "doing" => "in_progress",
                                    _ => "pending",
                                }
                                .into(),
                            })
                            .collect();
                        p.step = Some(format!("{done}/{}", counted.len()));
                        p.current = plan.current().map(|c| c.text.clone());
                        p.source = "plan".into();
                        p.approximate = false;
                        p.percent = p.percent.max(pct);
                    }
                });
            }
            // Оценка агента «ПРОГРЕСС: N%» — тоже доказательство (пока не устарела).
            if let Some(se) = p.self_estimate.as_ref().filter(|s| !s.stale && s.percent > p.percent && t.status != "done") {
                p.percent = se.percent.min(99);
                p.approximate = false;
            }
            if let Some(f) = facts.remove(&t.id) {
                crate::task_view::apply_floor(&mut p, t, &f);
            }
            (t.id.clone(), p)
        })
        .collect()
}
