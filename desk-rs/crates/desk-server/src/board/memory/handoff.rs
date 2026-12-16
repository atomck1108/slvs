//! Разрыв и передача дел: пометка разрыва, блок «[S.L.V.S. — передача дел]», подготовка сообщения, конец хода.

use super::*;

// ---------- разрыв и передача дел ----------

/// Разрыв в разговоре агента: следующий ход начнётся с передачи дел (одной на все причины).
pub fn mark_handoff(desk: &Desk, pid: &str, agent: &Agent, reason: &str) {
    if !desk.config().board.memory.enabled {
        return;
    }
    desk.board.memory.update(pid, agent, |m| {
        if !m.handoff.iter().any(|r| r == reason) {
            m.handoff.push(reason.to_string());
        }
    });
}

/// Передача дел сейчас (накопленные поводы и `reason`) — текстом для сессии, которая сама положит его
/// в начало следующего сообщения (после `/clear` сообщение владельца уже ждёт в её очереди).
pub fn handoff_now(desk: &Desk, pid: &str, agent: &Agent, reason: &str) -> Option<String> {
    if !desk.config().board.memory.enabled {
        return None;
    }
    let mut reasons = desk.board.memory.update(pid, agent, |m| std::mem::take(&mut m.handoff));
    if !reasons.iter().any(|r| r == reason) {
        reasons.push(reason.to_string());
    }
    let h = handoff_text(desk, pid, agent, &reasons)?;
    desk.board.memory.update(pid, agent, |m| {
        m.last_handoff_at = Some(store::now());
        m.handoffs += 1;
        m.turns_digest = None;
    });
    tracing::info!("доска {pid}: передача дел {agent:?}: {}", reasons.join("; "));
    Some(h)
}

/// Как дочитать опущенное из выжимки: подсказка для модели.
pub const READ_HISTORY_HINT: &str = "read_history(from, to) — ходы по номерам, read_history(query) — поиск по тексту";

/// Лента разговора `sdk` (транскрипт CLI) в типах desk-claude; `cwd` пусто — поиск по всем проектам.
pub async fn load_items(desk: &Desk, sdk: &str, cwd: &str) -> Vec<desk_claude::ChatItem> {
    let cwd = if cwd.is_empty() { desk.claude().find_stored_session(sdk).and_then(|s| s.cwd).unwrap_or_default() } else { cwd.to_string() };
    let items = desk.claude().load_history(sdk, &cwd).await.unwrap_or_default();
    serde_json::to_value(&items).ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

/// Новый разговор вместо `prev`: выжимка его ходов (бюджет `board.context.handoffTokens`) — в
/// ближайшую передачу дел, сам он — источник `read_history`. Разрыв отмечается отдельно (`mark_handoff`).
pub async fn attach_turns(desk: &Desk, pid: &str, agent: &Agent, prev: &str, cwd: &str) {
    if !desk.config().board.memory.enabled || prev.is_empty() {
        return;
    }
    let items = load_items(desk, prev, cwd).await;
    let turns = desk_claude::digest::turns(&items);
    let digest = desk_claude::digest::digest(&turns, desk.config().board.context.handoff_tokens, Some(READ_HISTORY_HINT));
    tracing::info!("доска {pid}: выжимка прежнего разговора {prev} для {agent:?}: ходов {}, {} байт", turns.len(), digest.as_ref().map_or(0, String::len));
    let r = HistoryRef { sdk: prev.to_string(), cwd: cwd.to_string() };
    desk.board.memory.update(pid, agent, |m| {
        m.turns_digest = digest;
        m.history_ref = Some(r);
    });
}

pub fn mark_session(desk: &Desk, s: &SessionState, reason: &str) {
    if let Some(a) = Agent::of(desk, s) {
        mark_handoff(desk, &s.project_id, &a, reason);
    }
}

/// Доска сейчас: живые задачи с номером, колонкой, состоянием агента, процентом и моделью.
pub(super) fn board_snapshot(desk: &Desk, pid: &str) -> String {
    let b = desk.board.get(pid);
    let progress = super::super::engine::progress(desk, pid);
    let mut lines = Vec::new();
    let mut waiting = Vec::new();
    for t in b.sorted().into_iter().filter(|t| t.status != "done").take(20) {
        let p = progress.get(&t.id).map(|p| format!(" · {}%", p.percent)).unwrap_or_default();
        let phase = t.phase_status.as_deref().map(|p| format!(" · {p}")).unwrap_or_default();
        let model = t.failover_model.as_deref().or(t.launched_model.as_deref()).filter(|m| !m.is_empty()).map(|m| format!(" · {m}")).unwrap_or_default();
        let frozen = if t.curator { " · curator does it" } else if t.frozen { " · frozen" } else { "" };
        lines.push(format!("- #{} «{}» — {}{phase}{p}{model}{frozen}", t.number, store::clip(&t.title, 80), t.status));
        if let Some(r) = t.blocked_reason.as_deref().filter(|_| matches!(t.phase_status.as_deref(), Some("blocked") | Some("asking"))) {
            waiting.push(format!("- #{}: {}", t.number, store::clip(r, 200)));
        }
    }
    let done: Vec<String> = b.tasks.iter().filter(|t| t.status == "done").rev().take(3).map(|t| format!("#{} «{}»", t.number, store::clip(&t.title, 60))).collect();
    let mut s = if lines.is_empty() { "- no tasks in progress".to_string() } else { lines.join("\n") };
    if !done.is_empty() {
        s.push_str(&format!("\nRecently in Done: {}", done.join(", ")));
    }
    if !waiting.is_empty() {
        s.push_str(&format!("\nAwaiting a decision:\n{}", waiting.join("\n")));
    }
    s
}

/// Записки без раздела сборки [`crate::ext::NOTES`] (личные данные владельца — только куратору).
pub(super) fn without_owner(text: &str) -> String {
    let Some((_, title)) = crate::ext::NOTES else { return text.to_string() };
    render(&parse(text).into_iter().filter(|(h, _)| !h.eq_ignore_ascii_case(title)).collect::<Vec<_>>())
}

/// Записки для передачи дел и входа снимка: от раздела — самые свежие строки (записи дописываются
/// в конец) в пределах [`SECTION_BUDGET`], от журнала — последние 10 строк.
pub(crate) fn state_for_handoff(text: &str, skip_journal: bool) -> String {
    parse(text)
        .into_iter()
        .filter(|(h, b)| !b.trim().is_empty() && !(skip_journal && h == JOURNAL))
        .map(|(h, b)| {
            let b = if h == JOURNAL {
                b.lines().rev().take(10).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
            } else {
                match clip_lines_tail(&b, SECTION_BUDGET) {
                    (kept, cut) if cut.is_empty() => kept,
                    (kept, cut) => format!("… ({} earlier lines omitted — get_state)\n{kept}", cut.lines().count()),
                }
            };
            format!("### {h}\n{b}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Текст передачи дел; `None` — передавать нечего (новый куратор без плана, состояния и задач).
pub fn handoff_text(desk: &Desk, pid: &str, agent: &Agent, reasons: &[String]) -> Option<String> {
    let mem = desk.board.memory.get(pid, agent);
    let state = desk.board.memory.state(pid, agent);
    let has_state = desk.board.memory.has_state(pid, agent);
    let project = super::super::project_ctx(&desk.config(), pid).map(|c| c.name).unwrap_or_else(|| pid.to_string());
    let why = reasons.join("; ");
    let mut out = vec![HANDOFF_OPEN.to_string()];
    match agent {
        Agent::Curator => {
            let b = desk.board.get(pid);
            if mem.plan.is_empty() && !has_state && mem.owner.is_empty() && b.tasks.is_empty() && mem.turns_digest.is_none() {
                return None;
            }
            out.push(format!(
                "You continue the work of the curator of project «{project}». What happened: {why}. The previous conversation may not have reached you in full — rely on the plan (below) and this state, not on memory."
            ));
            if has_state {
                let at = mem.state_updated_at.as_deref().map(|t| format!(", updated {}", hhmm(t))).unwrap_or_default();
                out.push(format!("## State{at}\n{}", state_for_handoff(&state, false)));
            }
            out.push(format!("## Board now\n{}", board_snapshot(desk, pid)));
        }
        Agent::Task(id) => {
            let t = desk.board.task(pid, id).ok()?;
            out.push(format!(
                "You continue the work of the agent of task #{} «{}» in project «{project}». What happened: {why}. The previous conversation may not have reached you in full — rely on the plan, the task and the notes below.",
                t.number, t.title
            ));
            if !t.description.trim().is_empty() {
                out.push(format!("## Task\n{}", store::clip(t.description.trim(), 1500)));
            }
            if !t.attachments.is_empty() {
                out.push(format!("## Task attachments (files)\n{}", t.attachments.iter().map(|a| format!("- {a}")).collect::<Vec<_>>().join("\n")));
            }
            let phase = [Some(t.status.clone()), t.pending_phase.clone(), t.phase_status.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            out.push(format!("## Where the task is\n{phase}{}", t.branch.as_deref().map(|b| format!(" · branch {b}")).unwrap_or_default()));
            if let Some(r) = t.last_report.as_deref().filter(|r| !r.trim().is_empty()) {
                out.push(format!("## Last summary\n{}", store::clip(r.trim(), 800)));
            }
            if has_state {
                out.push(format!("## Notes\n{}", state_for_handoff(&state, true)));
            } else if !desk.board.memory.archive(pid, agent).trim().is_empty() {
                out.push("## Notes\nThe earlier notes are archived (the task went to Done or they were compacted): get_state(section: \"archive\").".into());
            }
            let recent: Vec<String> = t.history.iter().rev().take(6).rev().map(|h| format!("- {} {}: {}", hhmm(&h.at), h.kind, store::clip(&h.text, 200))).collect();
            if !recent.is_empty() {
                out.push(format!("## Task history\n{}", recent.join("\n")));
            }
        }
        Agent::Chat(k) => {
            if mem.plan.is_empty() && !has_state && mem.turns_digest.is_none() {
                return None;
            }
            let what = if k == super::super::chat_plan::GENERAL { "the general chat".to_string() } else { format!("the chat of task {k}") };
            out.push(format!("You continue {what} of project «{project}». What happened: {why}. The previous conversation may not have reached you in full — rely on the plan and the notes."));
            if has_state {
                out.push(format!("## Notes\n{}", state_for_handoff(&state, true)));
            }
        }
    }
    if let Some(d) = mem.turns_digest.as_deref() {
        out.push(format!("{}\n{d}", desk_claude::oversize::TURNS_HEADING));
    }
    let owner: Vec<String> = mem
        .owner
        .iter()
        .map(|o| format!("- {} «{}»{}", hhmm(&o.at), store::clip(&o.text, 600), if o.answered { "" } else { " — reply not finished" }))
        .collect();
    if !owner.is_empty() {
        out.push(format!("## Owner's latest messages\n{}", owner.join("\n")));
    }
    out.push("Continue the current plan item. Update the state with update_state, the plan with plan_update / plan_step / plan_insert.".into());
    out.push(HANDOFF_CLOSE.to_string());
    Some(out.join("\n"))
}

/// Сообщение куратору или агенту задачи: в начало — передача дел (если был разрыв) и план.
/// Старые служебные блоки (сообщение, забранное при переключении) снимаются — без дублей.
pub fn prepare(desk: &Desk, s: &SessionState, msg: OutgoingMessage) -> OutgoingMessage {
    match Agent::of(desk, s) {
        Some(a) => prepare_for(desk, &s.project_id, &a, msg),
        None => msg,
    }
}

pub fn prepare_for(desk: &Desk, pid: &str, agent: &Agent, msg: OutgoingMessage) -> OutgoingMessage {
    // Подсказка об экономии вызовов (`efficiency/`) — строкой в конец сообщения, не в системный промпт.
    let mut msg = super::super::efficiency::nudge(desk, pid, agent, msg);
    if !desk.config().board.memory.enabled {
        return msg;
    }
    let body = desk_claude::injected::strip(&msg.prompt).into_owned();
    let reasons = desk.board.memory.update(pid, agent, |m| std::mem::take(&mut m.handoff));
    let mut head = String::new();
    if !reasons.is_empty() {
        if let Some(h) = handoff_text(desk, pid, agent, &reasons) {
            head.push_str(&h);
            head.push_str("\n\n");
            desk.board.memory.update(pid, agent, |m| {
                m.last_handoff_at = Some(store::now());
                m.handoffs += 1;
                m.turns_digest = None;
            });
            tracing::info!("доска {pid}: передача дел {agent:?}: {}", reasons.join("; "));
        }
    }
    // Тихие события доски (`wake.rs`, режим actionable) — пачкой в ход куратора.
    if *agent == Agent::Curator {
        if let Some(block) = super::super::wake::inbox_block(&super::super::wake::take_inbox(desk, pid)) {
            head.push_str(&block);
            head.push_str("\n\n");
        }
    }
    let plan = desk.board.memory.get(pid, agent).plan;
    // Сильной модели агента задачи (`prompt_tier.rs`) правило разбора сообщений не повторяется каждый раз.
    let block = plan.block(agent);
    let block = match agent {
        Agent::Task(id) if super::super::prompt_tier::for_task(desk, pid, id) == super::super::prompt_tier::Tier::Short => block.replace(&format!("\n{}", super::CLASSIFY_RULE), ""),
        _ => block,
    };
    head.push_str(&block);
    msg.prompt = format!("{head}\n\n{body}");
    msg
}

/// Владелец написал куратору или агенту (для передачи дел: «ответ не закончен»).
pub fn note_owner(desk: &Desk, s: &SessionState, text: &str) {
    // Обычный чат: конца хода панель не ловит — «ответ не закончен» висел бы вечно.
    let Some(a) = Agent::of(desk, s).filter(|a| !matches!(a, Agent::Chat(_))) else { return };
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    desk.board.memory.update(&s.project_id, &a, |m| {
        m.owner.push(OwnerMsg { at: store::now(), text: store::clip(text, 1500), answered: false });
        let n = m.owner.len();
        if n > OWNER_KEEP {
            m.owner.drain(..n - OWNER_KEEP);
        }
    });
}

/// Владелец убрал своё последнее сообщение (правка, удаление; сессия `s` уже перезапущена с `--resume`
/// на обрезанном разговоре): его нет и в «последних сообщениях владельца» передачи дел, а сам перезапуск
/// разрывом не считается — разговор тот же, только без убранного.
pub fn after_rewind(desk: &Desk, s: &SessionState, removed: &str) {
    let Some(a) = Agent::of(desk, s) else { return };
    let removed = store::clip(removed.trim(), 1500);
    let same = |t: &str| t.split_whitespace().eq(removed.split_whitespace());
    desk.board.memory.update(&s.project_id, &a, |m| {
        if let Some(i) = m.owner.iter().rposition(|o| same(&o.text)) {
            m.owner.remove(i);
        }
        m.handoff.retain(|r| !r.contains("разговор продолжен с --resume"));
    });
}

/// Ход закончился: сообщения владельца отвечены, счёт ходов без записей; пора — снимок.
pub fn on_turn_end(desk: &Arc<Desk>, pid: &str, agent: &Agent, is_error: bool, state: Option<&SessionState>) {
    let cfg = &desk.config().board.memory;
    if !cfg.enabled {
        return;
    }
    let n = desk.board.memory.update(pid, agent, |m| {
        if !is_error {
            m.owner.iter_mut().for_each(|o| o.answered = true);
        }
        m.turns_since_update += 1;
        m.turns_since_update
    });
    // Контекст близок к окну модели — скоро сожмётся: освежить записи заранее.
    let near_full = state.is_some_and(|s| {
        let w = s.model.as_deref().and_then(|m| desk.failover.cfg.context_window(m));
        matches!((s.context_tokens, w), (Some(u), Some(w)) if u * 4 > w * 3)
    });
    if (cfg.checkpoint_turns > 0 && n >= cfg.checkpoint_turns) || (near_full && n > 0) {
        spawn_checkpoint(desk, pid, agent, if near_full { "контекст почти полон" } else { "давно не обновлялось" });
    }
}

/// Агент сам обновил план или состояние.
pub(super) fn touched(desk: &Desk, pid: &str, agent: &Agent) {
    desk.board.memory.update(pid, agent, |m| m.turns_since_update = 0);
}
