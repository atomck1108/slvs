use chrono::{DateTime, Utc};

use super::transcript::{LastTurn, Marker};
use super::{ProgressItem, TaskProgress, IDLE_SECS, TOOL_ACTIVE_SECS};
use crate::types::AgtxTask;

// ---------- расчёт ----------

/// Что известно о задаче с доски.
#[derive(Debug, Clone, Default)]
pub struct TaskSnap {
    pub id: String,
    pub status: String,
    pub phase_status: Option<String>,
    pub agent_state: Option<String>,
    pub blocked_reason: Option<String>,
    pub worktree_path: Option<String>,
    pub pr_number: Option<i64>,
}

impl From<&AgtxTask> for TaskSnap {
    fn from(t: &AgtxTask) -> Self {
        TaskSnap {
            id: t.id.clone(),
            status: t.status.clone(),
            phase_status: t.phase_status.clone(),
            agent_state: t.agent_state.clone(),
            blocked_reason: t.blocked_reason.clone(),
            worktree_path: t.worktree_path.clone(),
            pr_number: t.pr_number,
        }
    }
}

/// Доля шкалы на фазу: (начало, конец).
pub fn stage_range(status: &str) -> (u8, u8) {
    STAGES.iter().find(|s| s.0 == status).map_or((0, 0), |s| (s.1, s.2))
}

/// Порядок фаз: (имя, начало шкалы, конец шкалы).
const STAGES: [(&str, u8, u8); 5] =
    [("backlog", 0, 0), ("planning", 3, 25), ("running", 25, 90), ("review", 90, 99), ("done", 100, 100)];

pub(super) fn stage_index(status: &str) -> u8 {
    STAGES.iter().position(|s| s.0 == status).unwrap_or(0) as u8
}

/// Что известно из файлов агента.
#[derive(Debug, Clone, Default)]
pub struct AgentView {
    pub todos: Option<Vec<ProgressItem>>,
    pub plan: Option<Vec<ProgressItem>>,
    pub last: Option<LastTurn>,
    pub last_at: Option<DateTime<Utc>>,
    pub marker: Option<Marker>,
}

/// Шкала «по шагам» без памяти: фаза + доля сделанного в ней.
pub fn compute(snap: &TaskSnap, view: &AgentView, now: DateTime<Utc>) -> TaskProgress {
    let (lo, hi) = stage_range(&snap.status);
    let ready = snap.phase_status.as_deref() == Some("ready");
    let list = view.todos.as_ref().filter(|t| !t.is_empty());
    let plan = view.plan.as_ref().filter(|p| !p.is_empty());
    let (source, items) = match (list, plan) {
        (Some(t), _) => ("todos", t.clone()),
        (None, Some(p)) => ("plan", p.clone()),
        _ => ("phase", vec![]),
    };
    let total = items.len();
    let done = items.iter().filter(|i| i.status == "completed").count();
    let active = items.iter().filter(|i| i.status == "in_progress").count();
    let marked = source == "todos" || done > 0;
    let stepped = marked && total > 0;
    let mut percent = lo as f64;
    if snap.status == "done" {
        percent = 100.0;
    } else if ready {
        percent = hi as f64;
    } else if stepped {
        percent = lo as f64 + (hi - lo) as f64 * (done as f64 + 0.5 * active as f64) / total as f64;
    } else if snap.status == "review" && snap.pr_number.is_some() {
        percent = 95.0;
    }
    let current = items.iter().find(|i| i.status == "in_progress").map(|i| i.text.clone());
    let idle_secs = view.last_at.map(|t| (now - t).num_seconds().max(0));
    let (activity, label) = activity(snap, view, idle_secs);
    TaskProgress {
        percent: percent.round().clamp(0.0, 100.0) as u8,
        stage: snap.status.clone(),
        step: stepped.then(|| format!("{done}/{total}")),
        current,
        activity: activity.into(),
        activity_label: label,
        idle_secs,
        updated_at: now.to_rfc3339(),
        source: source.into(),
        approximate: !stepped && snap.status != "done" && snap.status != "backlog" && !ready,
        items,
        self_estimate: None,
    }
}

fn minutes(secs: i64) -> String {
    if secs < 3600 { format!("{} мин", (secs / 60).max(1)) } else { format!("{} ч", secs / 3600) }
}

fn activity(snap: &TaskSnap, view: &AgentView, idle: Option<i64>) -> (&'static str, String) {
    if snap.status == "done" {
        return ("done", "готово".into());
    }
    if snap.status == "backlog" {
        return ("unknown", "в очереди".into());
    }
    if snap.phase_status.as_deref() == Some("exited") || snap.agent_state.as_deref() == Some("ended") {
        return ("exited", "агент вышел".into());
    }
    if snap.agent_state.as_deref() == Some("blocked") || snap.phase_status.as_deref() == Some("blocked") {
        let reason = snap.blocked_reason.as_deref().filter(|r| !r.is_empty());
        return ("blocked", reason.map_or("ждёт тебя".into(), |r| format!("ждёт тебя: {r}")));
    }
    let waiting = view.last == Some(LastTurn::Waiting) || snap.agent_state.as_deref() == Some("waiting");
    if waiting {
        return ("waiting", match idle {
            Some(s) if s >= 60 => format!("ждёт ответа · {}", minutes(s)),
            _ => "ждёт ответа".into(),
        });
    }
    match (idle, &view.last) {
        // Инструмент в работе — не простой, сколько бы ни молчал транскрипт (`cargo test`, сборка, до
        // лимита Bash в 10 мин). Только запись старше `TOOL_ACTIVE_SECS` — вероятно, осталась от
        // прерванного хода — снова считается простоем.
        (Some(s), Some(LastTurn::Tool(name))) if s < TOOL_ACTIVE_SECS => {
            ("tool", if s >= IDLE_SECS { format!("выполняет {name} · {}", minutes(s)) } else { format!("выполняет {name}") })
        }
        (Some(s), _) if s >= IDLE_SECS => ("idle", format!("простаивает {}", minutes(s))),
        (Some(_), Some(LastTurn::Thinking)) => ("thinking", "думает".into()),
        _ => match snap.phase_status.as_deref() {
            Some("working") => ("thinking", "работает".into()),
            Some("idle") => ("idle", "тишина".into()),
            Some("ready") => ("waiting", "фаза готова".into()),
            _ => ("unknown", "нет данных".into()),
        },
    }
}
