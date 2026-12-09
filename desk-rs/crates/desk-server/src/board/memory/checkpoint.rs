//! Снимок записок дешёвым вызовом модели (checkpoint) и снимок при закрытии панели.

use super::*;

// ---------- снимок (checkpoint) ----------

pub(super) fn running() -> &'static Mutex<HashSet<String>> {
    static R: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

pub fn spawn_checkpoint(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) {
    let (d, p, a, w) = (desk.clone(), pid.to_string(), agent.clone(), why.to_string());
    tokio::spawn(async move {
        if let Err(e) = checkpoint(&d, &p, &a, &w).await {
            tracing::info!("доска {p}: снимок состояния {a:?} не сделан: {e:#}");
        }
    });
}

/// Снимок с ожиданием не дольше `wait` (перед плановым разрывом); дальше — в фоне.
pub async fn checkpoint_before(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) {
    if !desk.config().board.memory.enabled {
        return;
    }
    let wait = Duration::from_secs(desk.config().board.memory.checkpoint_wait_secs);
    let (d, p, a, w) = (desk.clone(), pid.to_string(), agent.clone(), why.to_string());
    let h = tokio::spawn(async move { checkpoint(&d, &p, &a, &w).await });
    if wait.is_zero() {
        return;
    }
    let _ = tokio::time::timeout(wait, h).await;
}

pub(super) fn session_of(desk: &Desk, pid: &str, agent: &Agent) -> Option<String> {
    match agent {
        Agent::Curator => desk.board.get(pid).curator.session_id.clone(),
        Agent::Task(t) => desk.board.task(pid, t).ok().and_then(|t| t.session_id),
        Agent::Chat(k) => super::super::chat_plan::session(desk, pid, k).map(|s| s.id),
    }
}

/// Последние реплики ленты (владелец, модель) — для снимка.
async fn recent_turns(desk: &Desk, pid: &str, agent: &Agent) -> String {
    let Some(sid) = session_of(desk, pid, agent) else { return String::new() };
    let Ok(mut rx) = desk.claude().subscribe(&sid) else { return String::new() };
    let items = match tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
        Ok(Some(SessionEvent::Snapshot { items, .. })) => items,
        _ => vec![],
    };
    let mut lines: Vec<String> = items
        .iter()
        .filter_map(|i| match i {
            ChatItem::User { text, .. } => Some(format!("OWNER/PANEL: {}", store::clip(&desk_claude::injected::strip(text), 800))),
            ChatItem::Assistant { text, parent_id: None, .. } if !text.trim().is_empty() => Some(format!("AGENT: {}", store::clip(text, 800))),
            _ => None,
        })
        .collect();
    let n = lines.len();
    lines.drain(..n.saturating_sub(24));
    clip_tail(&lines.join("\n"), 9000)
}

/// Модели для снимка: `board.memory.summarizer` или доступные из цепочки роли — без Cursor и Grok
/// (пустые ответы и HTTP 429 на снимках куратора).
pub(super) async fn summarizer_models(desk: &Arc<Desk>, pid: &str, agent: &Agent) -> Vec<String> {
    let cfg = &desk.config().board.memory.summarizer;
    if !cfg.is_empty() {
        return cfg.clone();
    }
    let role = if *agent == Agent::Curator { crate::failover::Role::Curator } else { crate::failover::Role::Task };
    let env = crate::failover_desk::DeskFailoverEnv::shared(desk);
    desk.failover.usable(&*env, pid, role).await.into_iter().filter(|m| summarizer_ok(m)).take(3).collect()
}

/// Модель годится для снимка и сжатия: не маршрут Cursor и не Grok.
pub fn summarizer_ok(model: &str) -> bool {
    crate::models::route_of(model) != Some("cursor") && !model.to_ascii_lowercase().contains("grok")
}

/// Освежить состояние по последним ходам дешёвым вызовом модели через CLIProxy. Не блокирует
/// владельца: зовётся в фоне или с коротким ожиданием. `Ok(false)` — нечего освежать.
pub async fn checkpoint(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) -> anyhow::Result<bool> {
    let key = agent.key(pid);
    if !running().lock().unwrap().insert(key.clone()) {
        return Ok(false);
    }
    let r = checkpoint_inner(desk, pid, agent, why).await;
    running().lock().unwrap().remove(&key);
    match &r {
        Err(e) => desk.board.memory.update(pid, agent, |m| m.checkpoint_error = Some(store::clip(&format!("{e:#}"), 300))),
        // Снимок разросся сверх бюджета — сжатие (уже без замка снимка).
        Ok(true) => maybe_compact(desk, pid, agent, "записки после снимка сверх бюджета"),
        Ok(false) => {}
    }
    r
}

/// Кто ведёт записки — для заданий модели снимка и сжатия.
pub(super) fn who(agent: &Agent) -> String {
    match agent {
        Agent::Curator => "the project curator".to_string(),
        Agent::Task(t) => format!("the agent of task {t}"),
        Agent::Chat(k) => format!("chat {k}"),
    }
}

/// Задание модели снимка записок: записки читают только модели — по-английски (раздел о хозяине
/// снимок не видит и не переписывает).
pub(crate) fn checkpoint_system(who: &str) -> String {
    let wanted: Vec<&str> = SECTIONS.iter().filter(|(k, _)| *k != "journal").map(|(_, t)| *t).collect();
    format!(
        "You keep the working notes of {who} in S.L.V.S. Update the notes from the current notes, the plan and the latest turns. Return ONLY markdown with sections (headings exactly these): {}. Write briefly, to the point, in English (translate old notes written in Russian); keep everything from the old notes that is still true; do not invent; write paths and task numbers (#N) exactly. Leave a section empty if there is nothing to say.",
        wanted.iter().map(|t| format!("## {t}")).collect::<Vec<_>>().join(", ")
    )
}

async fn checkpoint_inner(desk: &Arc<Desk>, pid: &str, agent: &Agent, why: &str) -> anyhow::Result<bool> {
    // Обычный чат без плана и записей: освежать нечего (лишний вызов модели).
    if matches!(agent, Agent::Chat(_)) && desk.board.memory.get(pid, agent).plan.is_empty() && !desk.board.memory.has_state(pid, agent) {
        return Ok(false);
    }
    let turns = recent_turns(desk, pid, agent).await;
    if turns.trim().is_empty() {
        return Ok(false);
    }
    let mem = desk.board.memory.get(pid, agent);
    let state = desk.board.memory.state(pid, agent);
    let models = summarizer_models(desk, pid, agent).await;
    if models.is_empty() {
        bail!("нет доступной модели для снимка");
    }
    let target = crate::cliproxy::cliproxy_target(&*desk.env)?;
    let system = checkpoint_system(&who(agent));
    let user = format!(
        "CURRENT NOTES:\n{}\n\nPLAN:\n{}\n\nLATEST TURNS:\n{turns}",
        // Факты о хозяине снимок не переписывает — и дешёвой модели их не отдаём.
        state_for_handoff(&without_owner(&state), true),
        mem.plan.block(agent)
    );
    let mut errors = Vec::new();
    for m in &models {
        let body = json!({
            "model": m,
            "max_tokens": 1500,
            "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
        });
        match crate::model_router::spend_as(pid, "service/checkpoint", crate::model_router::ask(&desk.http, &target.base_url, &target.token, &body, Duration::from_secs(60))).await {
            Ok(text) => {
                let fresh = parse(&text);
                if fresh.is_empty() {
                    errors.push(format!("{m}: ответ без разделов"));
                    continue;
                }
                // Строки, которых в новых записках нет, — в архив: снимок переписывает разделы целиком.
                let mut gone = String::new();
                desk.board.memory.edit_state(pid, agent, Some("checkpoint"), |secs| {
                    let old = secs.clone();
                    for (h, b) in fresh {
                        if let Some(t) = section_title(&h).filter(|t| *t != JOURNAL) {
                            if !b.trim().is_empty() {
                                let _ = set_section(secs, t, &b, false);
                            }
                        }
                    }
                    gone = removed_lines(&old, secs);
                })?;
                desk.board.memory.add_archive(pid, agent, &format!("снимок ({why})"), &gone)?;
                desk.board.memory.update(pid, agent, |mm| {
                    mm.turns_since_update = 0;
                    mm.checkpoint_at = Some(store::now());
                    mm.checkpoint_error = None;
                });
                tracing::info!("доска {pid}: снимок состояния {agent:?} ({why}) моделью {m}");
                super::super::session::changed(desk, pid);
                return Ok(true);
            }
            Err(e) => errors.push(format!("{m}: {e:#}")),
        }
    }
    Err(anyhow!("{}", errors.join("; ")))
}

/// Закрытие панели: снимок записей кураторов, у которых были ходы без записей (не дольше `wait`).
pub async fn checkpoint_all(desk: &Arc<Desk>, wait: Duration) {
    if !desk.config().board.memory.enabled {
        return;
    }
    let pids: Vec<String> = desk.config().projects.iter().map(|p| p.id.clone()).filter(|p| super::super::native(&desk.config(), p)).collect();
    let mut jobs = Vec::new();
    for pid in pids {
        if desk.board.memory.get(&pid, &Agent::Curator).turns_since_update == 0 || session_of(desk, &pid, &Agent::Curator).is_none() {
            continue;
        }
        let d = desk.clone();
        jobs.push(tokio::spawn(async move { checkpoint(&d, &pid, &Agent::Curator, "панель закрывается").await }));
    }
    if jobs.is_empty() {
        return;
    }
    let _ = tokio::time::timeout(wait, async {
        for j in jobs {
            let _ = j.await;
        }
    })
    .await;
}
