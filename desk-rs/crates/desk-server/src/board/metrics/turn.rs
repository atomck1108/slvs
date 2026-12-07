//! Ход сессии и ожидание куратора: запись в журнал.

use super::*;

/// Ожидание ответа куратора в `ask_curator`: время — в метрики задачи.
pub async fn timed<T>(desk: &crate::Desk, pid: &str, task: &str, wait: impl std::future::Future<Output = T>) -> T {
    let asked = std::time::Instant::now();
    let r = wait.await;
    desk.board.metrics.wait(pid, task, "curator", asked.elapsed());
    r
}

// ---------- ход сессии ----------

/// Настоящая стоимость хода от BotHub: запросы прослойки этой сессии за время хода, $.
/// `None` — таких запросов нет или BotHub не вернул `usage.cost`.
pub fn bothub_cost(records: &[crate::bothub_usage::UsageRecord], session: &str, from: i64, to: i64) -> Option<f64> {
    records
        .iter()
        .filter(|r| r.session.as_deref() == Some(session))
        .filter(|r| crate::bothub_usage::parse_ts(&r.ts).is_some_and(|t| (from..=to).contains(&t.timestamp_millis())))
        .filter_map(|r| r.cost)
        .reduce(|a, b| a + b)
}

/// Ход сессии закончился: у задачи доски или куратора — в журнал проекта.
pub fn on_turn(desk: &Arc<crate::Desk>, u: &crate::claude_api::TurnTokens) {
    let pid = u.project_id.as_str();
    let cfg = desk.config();
    if !super::super::native(&cfg, pid) || !desk.board.stored(pid) {
        return;
    }
    let b = desk.board.get(pid);
    let (task, phase, fallback) = if b.curator.session_id.as_deref() == Some(u.session_id.as_str()) {
        (None, "curator".to_string(), b.curator.model.clone())
    } else if let Some(t) = b.tasks.iter().find(|t| t.session_id.as_deref() == Some(u.session_id.as_str())) {
        (Some(t.id.clone()), t.status.clone(), t.failover_model.clone().or_else(|| t.launched_model.clone()))
    } else if let Some(t) = b.tasks.iter().find(|t| t.gate.as_ref().and_then(|g| g.review_session.as_deref()) == Some(u.session_id.as_str())) {
        // Независимый ревьюер ворот: его деньги — тоже траты задачи.
        (Some(t.id.clone()), PHASE_GATE.to_string(), None)
    } else {
        return;
    };
    let model = u
        .model
        .clone()
        .or(fallback)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| if task.is_some() { cfg.board.default_model.clone() } else { "default".into() });
    // Оценка Claude Code верна только для моделей Claude; у других маршрутов — без цены.
    let priced = crate::provider_health::route_key(Some(&model)) == "claude";
    // Ход через прослойку BotHub: настоящая стоимость его запросов (с запасом на начало хода).
    let now = now_millis();
    let real_cost = if desk.bothub.config.is_bothub_model(Some(&model)) {
        bothub_cost(&desk.bothub.store.records(), &u.session_id, now - u.duration_ms as i64 - 15_000, now + 1_000)
    } else {
        None
    };
    let task_id = task.clone();
    let turn = Turn {
        task,
        phase,
        model,
        input: u.input_tokens,
        output: u.output_tokens,
        cache_read: u.cache_read_tokens,
        cache_write: u.cache_creation_tokens,
        cost: priced.then_some(u.cost_usd),
        ms: u.duration_ms,
        error: u.is_error,
        session: Some(u.session_id.clone()),
        real_cost,
        exact: false,
    };
    let gate = turn.phase == PHASE_GATE;
    desk.board.metrics.record(pid, Ev::Turn(turn));
    // Между ходами: бюджет задачи и кэш промптов (`budget.rs`). Ход ревьюера идёт внутри ворот —
    // порог бюджета проверит следующий ход агента.
    if !gate {
        super::super::budget::after_turn(desk, pid, task_id.as_deref(), &u.session_id);
    }
}
