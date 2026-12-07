//! Маршруты панели: просмотр и правка памяти, ответы владельца на вопросы плана.

use super::*;

// ---------- маршруты ----------

/// Чей план в маршрутах: `task` — агент задачи, `chat` — обычный чат, иначе куратор.
pub fn agent_param(task: Option<&str>, chat: Option<&str>) -> Agent {
    let some = |v: Option<&str>| v.map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    match (some(task), some(chat)) {
        (Some(t), _) => Agent::Task(t),
        (None, Some(c)) => Agent::Chat(c),
        _ => Agent::Curator,
    }
}

/// `GET /api/p/:pid/board/memory?task=<id>` — план, записи, служебное.
pub fn view(desk: &Desk, pid: &str, task: Option<&str>) -> Value {
    view_of(desk, pid, &agent_param(task, None))
}

/// `GET /api/p/:pid/board/memory?task=<id>|chat=<ключ>` — план, записи, служебное.
pub fn view_of(desk: &Desk, pid: &str, agent: &Agent) -> Value {
    let agent = agent.clone();
    let m = desk.board.memory.get(pid, &agent);
    let mut v = json!({
        "plan": m.plan,
        "line": m.plan.line(),
        "cap": agent.cap(),
        "state": desk.board.memory.state(pid, &agent),
        "stateUpdatedAt": m.state_updated_at,
        "stateUpdatedBy": m.state_updated_by,
        "pendingHandoff": m.handoff,
        "lastHandoffAt": m.last_handoff_at,
        "handoffs": m.handoffs,
        "turnsSinceUpdate": m.turns_since_update,
        "checkpointAt": m.checkpoint_at,
        "checkpointError": m.checkpoint_error,
        "questions": m.plan.steps.iter().filter(|s| s.waiting() && s.waiting_for.as_deref().unwrap_or("owner") == "owner").map(|s| json!({ "item": s.id, "text": s.text, "question": s.question })).collect::<Vec<_>>(),
    });
    crate::ext::plan_view(desk, pid, &agent, &m.plan, &mut v);
    v
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryBody {
    pub task: Option<String>,
    /// Обычный чат: ключ плана (`chat_plan.rs`).
    pub chat: Option<String>,
    pub plan: Option<Plan>,
    pub state: Option<String>,
}

/// `POST /api/p/:pid/board/memory {task?, plan?, state?}` — правка владельцем (без пределов и
/// проверки «команда или направление»: владелец решает сам).
pub async fn edit(desk: &Arc<Desk>, pid: &str, body: MemoryBody) -> anyhow::Result<Value> {
    let agent = agent_param(body.task.as_deref(), body.chat.as_deref());
    let mut notes = Vec::new();
    if let Some(mut plan) = body.plan {
        let old = desk.board.memory.get(pid, &agent).plan;
        let mut next = old.next_id.max(plan.steps.iter().chain(plan.archive.iter()).map(|s| s.id).max().unwrap_or(0));
        let mut seen: HashSet<u32> = plan.archive.iter().map(|s| s.id).collect();
        for s in plan.steps.iter_mut() {
            s.status = norm_status(&s.status).unwrap_or("todo").to_string();
            if s.id == 0 || !seen.insert(s.id) {
                next += 1;
                s.id = next;
                seen.insert(s.id);
            }
        }
        plan.steps.retain(|s| !s.text.trim().is_empty());
        if let Some(d) = plan.steps.iter().find(|s| s.status == "doing").map(|s| s.id) {
            single_doing(&mut plan, d);
        }
        plan.archive_done();
        plan.next_id = next.max(plan.steps.iter().chain(plan.archive.iter()).map(|s| s.id).max().unwrap_or(0));
        plan.updated_at = Some(store::now());
        plan.updated_by = Some("owner".into());
        desk.board.memory.update(pid, &agent, |m| m.plan = plan);
        notes.push("владелец изменил план".to_string());
    }
    if let Some(state) = body.state {
        desk.board.memory.set_state(pid, &agent, &state, "owner")?;
    }
    notify_plan(desk, pid, &agent, &notes).await;
    super::super::session::changed(desk, pid);
    Ok(view_of(desk, pid, &agent))
}

/// Ответ владельца на вопрос по пункту: в пункт (виден в блоке плана), пункт снова открыт.
/// `None` — такого вопроса нет.
pub fn answer_item(desk: &Desk, pid: &str, item: u32, text: &str) -> Option<Step> {
    super::super::decisions::settle_elsewhere(desk, &format!("plan:{pid}:{item}"), text);
    answer_item_for(desk, pid, &Agent::Curator, item, text)
}

/// Ответ владельца в пункт плана `agent` (куратор, обычный чат).
pub fn answer_item_for(desk: &Desk, pid: &str, agent: &Agent, item: u32, text: &str) -> Option<Step> {
    desk.board.memory.update(pid, agent, |m| {
        let s = m.plan.steps.iter_mut().find(|s| s.id == item && s.active())?;
        s.answer = Some(store::clip(text.trim(), 2000));
        if s.waiting() {
            s.status = "todo".into();
        }
        s.waiting_for = None;
        s.note = Some(format!("ответ получен: {}", store::clip(text.trim(), 160)));
        let out = s.clone();
        m.plan.updated_at = Some(store::now());
        m.plan.updated_by = Some("owner".into());
        Some(out)
    })
}

/// Открытые вопросы владельцу (пункты, ждущие его).
pub fn owner_questions(plan: &Plan) -> Vec<&Step> {
    plan.steps.iter().filter(|s| s.waiting() && s.waiting_for.as_deref().unwrap_or("owner") == "owner" && s.question.is_some()).collect()
}
