//! «Пульс» доски для компаньона куратора: заметные владельцу смены состояния задачи
//! (`DeskEvent::BoardPulse`). Считается в `Board::update_task` по состоянию до и после правки, так
//! что любой путь (фаза, автопуть, кнопка, MCP) даёт одно и то же событие.

use serde::{Deserialize, Serialize};

use super::store::Task;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PulseKind {
    /// Агент взялся за фазу (`phaseStatus` → `working`).
    Working,
    /// Ход фазы закончился без ошибки (`working` → готово, ждёт, очередь…).
    Idle,
    /// Фаза упала или задача встала (`failed`, `blocked`, процесс агента вышел с причиной — `exited`).
    Failed,
    /// Задача в Done (влита или закрыта).
    Done,
}

/// Снимок того, что важно для пульса: статус, состояние фазы и есть ли причина остановки.
pub type Snap = (String, Option<String>, bool);

pub fn snap(t: &Task) -> Snap {
    (t.status.clone(), t.phase_status.clone(), t.blocked_reason.is_some())
}

/// Что произошло между снимками; `None` — для компаньона ничего заметного.
pub fn pulse_kind(before: &Snap, after: &Snap) -> Option<PulseKind> {
    if before == after {
        return None;
    }
    let (bs, bp) = (before.0.as_str(), before.1.as_deref());
    let (s, p) = (after.0.as_str(), after.1.as_deref());
    if s == "done" && bs != "done" {
        return Some(PulseKind::Done);
    }
    if p == bp {
        return None;
    }
    match p {
        Some("working") => Some(PulseKind::Working),
        Some("failed" | "blocked") => Some(PulseKind::Failed),
        // Процесс агента завершился с причиной (упал, перезапуск, остановлена); без причины — заморозка.
        Some("exited") if after.2 => Some(PulseKind::Failed),
        _ if bp == Some("working") => Some(PulseKind::Idle),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(status: &str, phase: Option<&str>) -> Snap {
        (status.into(), phase.map(String::from), false)
    }

    #[test]
    fn kinds() {
        assert_eq!(pulse_kind(&s("running", Some("queued")), &s("running", Some("working"))), Some(PulseKind::Working));
        assert_eq!(pulse_kind(&s("running", Some("working")), &s("running", Some("ready"))), Some(PulseKind::Idle));
        assert_eq!(pulse_kind(&s("running", Some("working")), &s("running", Some("failed"))), Some(PulseKind::Failed));
        assert_eq!(pulse_kind(&s("review", Some("ready")), &s("review", Some("blocked"))), Some(PulseKind::Failed));
        assert_eq!(pulse_kind(&s("review", Some("ready")), &s("done", None)), Some(PulseKind::Done));
        let crashed = ("planning".to_string(), Some("exited".to_string()), true);
        assert_eq!(pulse_kind(&s("planning", Some("working")), &crashed), Some(PulseKind::Failed), "процесс агента упал");
        assert_eq!(pulse_kind(&s("planning", Some("working")), &s("planning", Some("exited"))), Some(PulseKind::Idle), "заморозка — не ошибка");
        assert_eq!(pulse_kind(&s("done", None), &s("done", None)), None, "без перемен — тихо");
        assert_eq!(pulse_kind(&s("planning", Some("ready")), &s("running", Some("ready"))), None, "смена колонки без фазы — тихо");
        assert_eq!(pulse_kind(&s("backlog", None), &s("planning", Some("queued"))), None, "очередь — не работа");
        assert_eq!(pulse_kind(&s("planning", Some("working")), &s("running", Some("working"))), None, "работа идёт дальше");
    }
}
