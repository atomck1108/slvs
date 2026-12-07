//! События доски в плане: отметки пунктов по ссылкам на задачи и заметки об изменении плана.

use super::*;

// ---------- события доски ----------

fn ref_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"#(\d{1,4})(\s*)([✓●○⏸✗])").unwrap())
}

fn task_mark(t: &store::Task) -> &'static str {
    match t.status.as_str() {
        "done" => "✓",
        "backlog" if t.session_id.is_none() && t.sdk_session_id.is_none() => "○",
        _ if t.frozen => "⏸",
        _ => "●",
    }
}

/// Событие задачи доски: строка в журнал куратора и отметки «#N ✓/●/○» в пунктах его плана.
/// Возвращает заметки о пунктах, которые изменились («пункт 2 обновлён: #1 ✓ #2 ●»).
pub fn board_event(desk: &Desk, pid: &str, task_id: &str, what: &str) -> Vec<String> {
    if !desk.config().board.memory.enabled {
        return vec![];
    }
    let b = desk.board.get(pid);
    let Some(t) = b.task(task_id) else { return vec![] };
    journal(desk, pid, &format!("#{} «{}»: {what}", t.number, store::clip(&t.title, 60)));
    let marks: HashMap<u64, &'static str> = b.tasks.iter().map(|t| (t.number, task_mark(t))).collect();
    sync_refs(desk, pid, &marks)
}

fn sync_refs(desk: &Desk, pid: &str, marks: &HashMap<u64, &'static str>) -> Vec<String> {
    desk.board.memory.update(pid, &Agent::Curator, |m| {
        let mut notes = Vec::new();
        for s in m.plan.steps.iter_mut().filter(|s| s.active()) {
            let new = ref_re()
                .replace_all(&s.text, |c: &regex::Captures| {
                    let n: u64 = c[1].parse().unwrap_or(0);
                    let mk = marks.get(&n).copied().unwrap_or(&c[3]).to_string();
                    let mk = if c[3] == *"✗" { "✗".to_string() } else { mk };
                    format!("#{}{}{}", &c[1], &c[2], mk)
                })
                .into_owned();
            if new != s.text {
                s.text = new;
                let refs: Vec<String> = ref_re().captures_iter(&s.text).map(|c| format!("#{} {}", &c[1], &c[3])).collect();
                let all_done = !refs.is_empty() && ref_re().captures_iter(&s.text).all(|c| &c[3] == "✓" || &c[3] == "✗");
                notes.push(format!("пункт {} обновлён: {}", s.id, refs.join(" ")));
                if all_done {
                    s.status = "done".into();
                    s.done_at = Some(store::now());
                    s.note = Some("все задачи пункта готовы".into());
                    notes.push(format!("пункт {} сделан (все задачи готовы) и убран в «Сделано»", s.id));
                }
            }
        }
        if !notes.is_empty() {
            m.plan.archive_done();
            m.plan.updated_at = Some(store::now());
            m.plan.updated_by = Some("board".into());
        }
        notes
    })
}

/// Заметки об изменении плана — в ленту сессии агента (без хода модели).
pub async fn notify_plan(desk: &Desk, pid: &str, agent: &Agent, notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    let plan = desk.board.memory.get(pid, agent).plan;
    let text = format!("План: {}{}", notes.join("; "), plan.line().map(|l| format!(" · {}", l.trim_start_matches("План: "))).unwrap_or_default());
    if let Some(sid) = session_of(desk, pid, agent) {
        let _ = desk.claude().post_notice(&sid, &text).await;
    }
    super::super::session::changed(desk, pid);
}
