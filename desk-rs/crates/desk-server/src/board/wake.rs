//! Пробуждение куратора по событиям доски. Каждая заметка панели (отчёт или вопрос агента, фаза,
//! задача готова или упала, разрешение ушло владельцу…) имеет класс [`Wake`], и фильтр [`decide`]
//! без вызова модели решает, что с ней делать:
//! - `Now` (вопрос агента, разрешение куратору, сессия упала, ворота встали…) уходит сразу, как раньше;
//! - `Act` (разрешение ушло владельцу, возврат с ворот, конфликт слияния…) будит через активный
//!   режим (`autopilot::event_wake`: пределы, пауза, план с открытыми пунктами);
//! - `Info` («фаза перешла сама», «влита и в Done», «ход закончен» на автопути) и `Report`
//!   (промежуточный отчёт) в режиме `actionable` хода не запускают: ложатся во входящие и приходят
//!   пачкой с ближайшим ходом куратора (`take_inbox`). Будят, только если совпали с подпиской
//!   куратора (`wake_on`, `wake_subs.rs`).
//!
//! Режим `curatorWake.mode: "all"` (настройки проекта) — прежнее поведение: событие без пробуждения
//! будит куратора, если в плане есть открытые пункты.
//!
//! Заметки, которые будят, копятся `curatorWake.debounceSeconds` (10 с) и уходят одним сообщением.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::Desk;

/// Класс события доски для фильтра пробуждений.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// Требует куратора сейчас: доставить сразу (без пределов активного режима), как прежнее `wake: true`.
    Now,
    /// Требует действия куратора, но будит через активный режим (пределы, пауза).
    Act,
    /// Информационное: само не будит в режиме `actionable`.
    Info,
    /// Промежуточный отчёт агента: информационное, но подписка «отчёт #N» на него срабатывает.
    Report,
}

impl From<bool> for Wake {
    fn from(wake: bool) -> Wake {
        if wake {
            Wake::Now
        } else {
            Wake::Info
        }
    }
}

/// `curatorWake.mode`: какие события будят куратора сами.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Прежнее поведение: любое событие будит, если в плане есть открытые пункты.
    All,
    /// Только события, требующие действия куратора, и совпавшие с подпиской.
    #[default]
    Actionable,
}

impl Mode {
    pub fn parse(v: Option<&serde_json::Value>) -> Mode {
        match v.and_then(serde_json::Value::as_str).map(str::trim) {
            Some("all") => Mode::All,
            _ => Mode::Actionable,
        }
    }
}

/// Что делать с событием.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Доставить с пробуждением сразу (прежнее `wake: true`).
    Deliver,
    /// Разбудить активным режимом: `forced` — совпала подписка (будит и при пустом плане).
    Event { forced: bool },
    /// Во входящие, без хода.
    Inbox,
}

/// Решение фильтра: класс события, режим проекта и совпала ли подписка куратора.
pub fn decide(mode: Mode, kind: Wake, subscribed: bool) -> Route {
    match (mode, kind) {
        (_, Wake::Now) => Route::Deliver,
        (Mode::All, Wake::Report) => Route::Deliver,
        (Mode::All, Wake::Act | Wake::Info) => Route::Event { forced: subscribed },
        (Mode::Actionable, Wake::Act) => Route::Event { forced: subscribed },
        (Mode::Actionable, Wake::Info | Wake::Report) if subscribed => Route::Event { forced: true },
        (Mode::Actionable, Wake::Info | Wake::Report) => Route::Inbox,
    }
}

/// Заметка в очереди: текст и что с ней делать.
#[derive(Default)]
struct Queue {
    notes: Vec<(String, Route)>,
    files: Vec<String>,
    /// Таймер сбора уже идёт.
    armed: bool,
}

fn queues() -> &'static Mutex<HashMap<String, Queue>> {
    static Q: OnceLock<Mutex<HashMap<String, Queue>>> = OnceLock::new();
    Q.get_or_init(Default::default)
}

fn key(desk: &Desk, pid: &str) -> String {
    format!("{}#{pid}", desk.paths.data_dir.display())
}

/// Сколько событий ждут отправки куратору.
pub fn pending(desk: &Desk, pid: &str) -> usize {
    queues().lock().unwrap().get(&key(desk, pid)).map(|q| q.notes.len()).unwrap_or(0)
}

/// Заметка куратору: `None` — взята очередью (доставит таймер) или пробуждением; `Some(wake)` —
/// доставить сейчас прежним путём (`deliver_curator`) с этим флагом пробуждения.
/// Без очереди (`debounceSeconds` не задан) событие, которое будит активным режимом, ложится во
/// входящие и сразу будит куратора.
pub fn take(desk: &Arc<Desk>, pid: &str, text: &str, kind: Wake, subscribed: bool, files: &[String]) -> Option<bool> {
    if !desk.config().board.wake_curator {
        return Some(kind == Wake::Now);
    }
    let t = super::tuning::get(desk, pid);
    let route = decide(t.wake_mode, kind, subscribed);
    if let Route::Event { forced } = route {
        // Будить нельзя (выключено, пауза, стоп, а без подписки — пустой план) — во входящие, как раньше.
        let may = if forced { super::autopilot::wants_forced(desk, pid) } else { super::autopilot::wants_events(desk, pid) };
        if !may {
            return Some(false);
        }
    }
    let Some(window) = t.wake_debounce else {
        return match route {
            Route::Deliver => Some(true),
            Route::Inbox => Some(false),
            Route::Event { forced } => {
                let (d, p, line) = (desk.clone(), pid.to_string(), text.to_string());
                tokio::spawn(async move {
                    // Заметка уже во входящих: в режиме actionable её принесёт `take_inbox` хода.
                    let lines = if t.wake_mode == Mode::All { vec![line] } else { vec![] };
                    let _ = super::autopilot::event_wake_mode(&d, &p, &lines, forced).await;
                });
                Some(false)
            }
        };
    };
    if route == Route::Inbox {
        return Some(false);
    }
    let arm = {
        let mut q = queues().lock().unwrap();
        let q = q.entry(key(desk, pid)).or_default();
        q.notes.push((text.to_string(), route));
        q.files.extend(files.iter().cloned());
        !std::mem::replace(&mut q.armed, true)
    };
    if arm {
        arm_flush(desk, pid, window);
    }
    None
}

fn arm_flush(desk: &Arc<Desk>, pid: &str, window: Duration) {
    let (d, p) = (desk.clone(), pid.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(window).await;
        flush(&d, &p).await;
    });
}

/// Ход куратора закончился: события, отложенные на время хода, — через окно сбора.
pub fn kick(desk: &Arc<Desk>, pid: &str) {
    let window = super::tuning::get(desk, pid).wake_debounce.unwrap_or(Duration::ZERO);
    let arm = {
        let mut q = queues().lock().unwrap();
        match q.get_mut(&key(desk, pid)) {
            Some(q) if !q.notes.is_empty() => !std::mem::replace(&mut q.armed, true),
            _ => false,
        }
    };
    if arm {
        arm_flush(desk, pid, window);
    }
}

/// Отправить накопленное одним сообщением.
pub async fn flush(desk: &Arc<Desk>, pid: &str) {
    let (notes, files) = {
        let mut q = queues().lock().unwrap();
        let Some(q) = q.get_mut(&key(desk, pid)) else { return };
        q.armed = false;
        (std::mem::take(&mut q.notes), std::mem::take(&mut q.files))
    };
    if notes.is_empty() {
        return;
    }
    let lines: Vec<String> = notes.iter().map(|(t, _)| t.clone()).collect();
    if notes.iter().any(|(_, r)| *r == Route::Deliver) {
        // Есть заметка с пробуждением — как раньше, но одним сообщением.
        let text = if lines.len() == 1 { lines[0].clone() } else { format!("[S.L.V.S.] События доски ({}):\n{}", lines.len(), lines.join("\n")) };
        super::session::deliver_curator(desk, pid, &text, true, &files).await;
        return;
    }
    let forced = notes.iter().any(|(_, r)| *r == Route::Event { forced: true });
    match super::autopilot::event_wake_mode(desk, pid, &lines, forced).await {
        Ok(_) => {}
        // Ход идёт — события дождутся его конца (`kick` из `autopilot::on_turn_end`).
        Err(super::autopilot::Block::Wait(r)) if r == super::autopilot::TURN_RUNNING => {
            let mut q = queues().lock().unwrap();
            let q = q.entry(key(desk, pid)).or_default();
            let mut back = notes;
            back.append(&mut q.notes);
            q.notes = back;
            q.files.splice(0..0, files);
        }
        // Будить нельзя (пауза, стоп, пределы) — заметки во входящие, как раньше.
        Err(_) => {
            for l in lines {
                super::session::deliver_curator(desk, pid, &l, false, &[]).await;
            }
        }
    }
}

/// Сколько тихих заметок прикладывать к ходу (последние; старые — только счётом).
const INBOX_ATTACH: usize = 30;

/// Тихие заметки (во входящих) — пачкой к ходу куратора, в режиме `actionable`; входящие очищаются.
/// В режиме `all` — как раньше: только через `get_notifications`.
pub fn take_inbox(desk: &Desk, pid: &str) -> Vec<String> {
    if !desk.config().board.wake_curator || super::tuning::get(desk, pid).wake_mode == Mode::All {
        return vec![];
    }
    let inbox = desk.board.update(pid, |b| std::mem::take(&mut b.curator.inbox)).unwrap_or_default();
    let skipped = inbox.len().saturating_sub(INBOX_ATTACH);
    let mut lines: Vec<String> = inbox.iter().skip(skipped).map(|h| super::store::clip(&h.text, 500)).collect();
    if skipped > 0 {
        lines.insert(0, format!("(ещё {skipped} заметок раньше — опущены)"));
    }
    lines
}

/// Блок тихих событий в начало сообщения куратору.
pub fn inbox_block(lines: &[String]) -> Option<String> {
    (!lines.is_empty()).then(|| format!("[S.L.V.S.] Quiet board events since your last turn (they did not wake you):\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Какое событие будит, а какое нет — в обоих режимах, с подпиской и без.
    #[test]
    fn filter_decision_table() {
        use Mode::*;
        use Route::*;
        use Wake::*;
        let cases = [
            // Режим actionable: само будит только требующее действия.
            (Actionable, Now, false, Deliver),
            (Actionable, Now, true, Deliver),
            (Actionable, Act, false, Event { forced: false }),
            (Actionable, Act, true, Event { forced: true }),
            (Actionable, Info, false, Inbox),
            (Actionable, Info, true, Event { forced: true }),
            (Actionable, Report, false, Inbox),
            (Actionable, Report, true, Event { forced: true }),
            // Режим all — прежнее поведение: отчёт будит сразу, остальное — активным режимом.
            (All, Now, false, Deliver),
            (All, Report, false, Deliver),
            (All, Act, false, Event { forced: false }),
            (All, Info, false, Event { forced: false }),
            (All, Info, true, Event { forced: true }),
        ];
        for (mode, kind, sub, want) in cases {
            assert_eq!(decide(mode, kind, sub), want, "{mode:?} {kind:?} подписка={sub}");
        }
    }

    #[test]
    fn mode_parse_defaults_to_actionable() {
        use serde_json::json;
        assert_eq!(Mode::parse(None), Mode::Actionable);
        assert_eq!(Mode::parse(Some(&json!("all"))), Mode::All);
        assert_eq!(Mode::parse(Some(&json!("actionable"))), Mode::Actionable);
        assert_eq!(Mode::parse(Some(&json!("чепуха"))), Mode::Actionable);
        assert_eq!(Wake::from(true), Wake::Now);
        assert_eq!(Wake::from(false), Wake::Info);
    }
}
