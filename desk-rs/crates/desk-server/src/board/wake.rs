//! Пробуждение куратора по событиям доски: заметки панели (отчёт или вопрос агента, фаза,
//! задача готова или упала, разрешение ушло владельцу…) копятся `curatorWake.debounceSeconds`
//! (10 с) и уходят куратору одним сообщением. Заметка «с пробуждением» уходит всегда (как раньше);
//! заметки «без пробуждения» будят куратора через активный режим (`autopilot::event_wake`), если в
//! плане есть открытые пункты и пределы позволяют, — иначе ложатся во входящие (`get_notifications`).
//!
//! Раньше заметка без пробуждения («ход закончен» на автопути, «влита и в Done») только ложилась во
//! входящие: если все пункты плана ждали агентов, куратор спал до сообщения владельца (ночью работа
//! вставала до «продолжи»).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::Desk;

#[derive(Default)]
struct Queue {
    /// (текст, будит ли сама заметка).
    notes: Vec<(String, bool)>,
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

/// Заметка куратору: в очередь (`true` — взята, доставит таймер) или прежним путём (`false`).
/// Без очереди (`debounceSeconds` не задан) событие без пробуждения всё равно будит куратора
/// активным режимом — сразу после того, как заметка ляжет во входящие.
pub fn take(desk: &Arc<Desk>, pid: &str, text: &str, wake: bool, files: &[String]) -> bool {
    if !desk.config().board.wake_curator {
        return false;
    }
    let t = super::tuning::get(desk, pid);
    let Some(window) = t.wake_debounce else {
        if !wake && super::autopilot::wants_events(desk, pid) {
            let (d, p, line) = (desk.clone(), pid.to_string(), text.to_string());
            tokio::spawn(async move {
                let _ = super::autopilot::event_wake(&d, &p, &[line]).await;
            });
        }
        return false;
    };
    // Событие без пробуждения при выключенном активном режиме или пустом плане — как раньше.
    if !wake && !super::autopilot::wants_events(desk, pid) {
        return false;
    }
    let arm = {
        let mut q = queues().lock().unwrap();
        let q = q.entry(key(desk, pid)).or_default();
        q.notes.push((text.to_string(), wake));
        q.files.extend(files.iter().cloned());
        !std::mem::replace(&mut q.armed, true)
    };
    if arm {
        arm_flush(desk, pid, window);
    }
    true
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
    if notes.iter().any(|(_, w)| *w) {
        // Есть заметка с пробуждением — как раньше, но одним сообщением.
        let text = if lines.len() == 1 { lines[0].clone() } else { format!("[S.L.V.S.] События доски ({}):\n{}", lines.len(), lines.join("\n")) };
        super::session::deliver_curator(desk, pid, &text, true, &files).await;
        return;
    }
    match super::autopilot::event_wake(desk, pid, &lines).await {
        Ok(_) => {}
        // Ход идёт — события дождутся его конца (`kick` из `autopilot::on_turn_end`).
        Err(super::autopilot::Block::Wait(r)) if r == super::autopilot::TURN_RUNNING => {
            let mut q = queues().lock().unwrap();
            let q = q.entry(key(desk, pid)).or_default();
            let mut back: Vec<(String, bool)> = notes;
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
