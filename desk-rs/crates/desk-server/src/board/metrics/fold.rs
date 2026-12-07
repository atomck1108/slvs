//! Свёртка журнала в сводки по задачам и куратору.

use super::*;

/// Отрезок времени задачи: этап, во что идёт, начало, конец.
#[derive(Debug, Clone)]
pub(super) struct Span {
    pub(super) task: String,
    pub(super) phase: String,
    pub(super) wait: String,
    pub(super) from: i64,
    pub(super) to: i64,
}

/// Сессия хода: задача (`None` — куратор) и id сессии панели.
pub type SessionKey = (Option<String>, String);

#[derive(Debug, Default)]
pub struct Folded {
    pub tasks: BTreeMap<String, TaskStats>,
    pub curator: Tok,
    /// Ходы куратора по поводу пробуждения (`auto`, `event`, `owner`, `other` — до первого замеченного).
    pub curator_by_wake: BTreeMap<String, Tok>,
    pub wakes: BTreeMap<String, u64>,
    /// Ходы по сессиям (задача; `None` — куратор): вход, чтение и запись кэша по порядку.
    pub session_turns: BTreeMap<SessionKey, Vec<(u64, u64, u64)>>,
    pub(super) spans: Vec<Span>,
}

/// Свернуть журнал: задачи с событиями от `since`; состояние на `since` — из последнего события до него.
pub fn fold(recs: &[Rec], since: i64, now: i64) -> Folded {
    let mut sorted: Vec<&Rec> = recs.iter().collect();
    sorted.sort_by_key(|r| r.t);
    let mut f = Folded::default();
    // Состояние до окна: последнее State, Meta, Kind и модель задачи.
    let mut before: HashMap<String, Rec> = HashMap::new();
    let mut meta: HashMap<String, (u64, String)> = HashMap::new();
    let mut kinds: HashMap<String, String> = HashMap::new();
    let mut sizes: HashMap<String, String> = HashMap::new();
    for r in &sorted {
        match &r.ev {
            Ev::Size { task, size } => {
                sizes.insert(task.clone(), size.clone());
            }
            Ev::Meta { task, number, title } => {
                meta.insert(task.clone(), (*number, title.clone()));
            }
            Ev::Kind { task, kind } => {
                kinds.insert(task.clone(), kind.clone());
            }
            Ev::State { task, .. } if r.t < since => {
                before.insert(task.clone(), Rec { t: since, ev: r.ev.clone() });
            }
            _ => {}
        }
    }
    let mut stream: Vec<Rec> = before.into_values().collect();
    stream.extend(sorted.iter().filter(|r| r.t >= since).map(|r| (*r).clone()));
    stream.sort_by_key(|r| r.t);

    let mut open: HashMap<String, Span> = HashMap::new();
    let mut last_model: HashMap<String, String> = HashMap::new();
    let mut wake = "other".to_string();
    let mut failover_at: Vec<(String, i64)> = Vec::new();
    // Задачи, у которых уже был возврат на доработку (для разбивки трат).
    let mut returned: std::collections::HashSet<String> = Default::default();
    for r in &stream {
        if let Some(id) = r.ev.task() {
            let s = f.tasks.entry(id.to_string()).or_insert_with(|| {
                let (number, title) = meta.get(id).cloned().unwrap_or_default();
                TaskStats { id: id.into(), number, title, kind: kinds.get(id).cloned(), size: sizes.get(id).cloned(), first_at: r.t, ..TaskStats::default() }
            });
            s.last_at = s.last_at.max(r.t);
        }
        if let Ev::Turn(t) = &r.ev {
            if let Some(sid) = &t.session {
                f.session_turns.entry((t.task.clone(), sid.clone())).or_default().push((t.input, t.cache_read, t.cache_write));
            }
        }
        match &r.ev {
            Ev::Turn(t) => match &t.task {
                Some(id) => {
                    let s = f.tasks.get_mut(id).expect("заведена выше");
                    s.tokens.add(t);
                    let gate = t.phase == PHASE_GATE;
                    // Ревьюер ворот — не модель задачи: в статистику моделей (маршрутизатор) не идёт.
                    if !gate {
                        s.by_model.entry(t.model.clone()).or_default().add(t);
                        last_model.insert(id.clone(), t.model.clone());
                    }
                    add_phase_model(&mut s.by_phase_model, &t.phase, t);
                    let spend_phase = if t.phase == "running" && returned.contains(id) { PHASE_REWORK } else { t.phase.as_str() };
                    add_phase_model(&mut s.spend, spend_phase, t);
                }
                None => {
                    f.curator.add(t);
                    f.curator_by_wake.entry(wake.clone()).or_default().add(t);
                }
            },
            Ev::State { task, phase, wait, .. } => {
                let next = Span { task: task.clone(), phase: phase.clone(), wait: wait.clone(), from: r.t, to: r.t };
                if let Some(mut sp) = open.insert(task.clone(), next) {
                    sp.to = r.t;
                    f.spans.push(sp);
                }
            }
            Ev::Model { task, model, failover } => {
                let s = f.tasks.get_mut(task).expect("заведена выше");
                s.model_switches += 1;
                if *failover {
                    s.failovers += 1;
                    failover_at.push((task.clone(), r.t));
                }
                last_model.insert(task.clone(), model.clone());
            }
            Ev::Ret { task, why, note } => {
                returned.insert(task.clone());
                let s = f.tasks.get_mut(task).expect("заведена выше");
                s.returns.add(why);
                if !note.is_empty() {
                    s.last_note = Some(note.clone());
                }
                let m = last_model.get(task).cloned().unwrap_or_default();
                s.returns_by_model.entry(m).or_default().add(why);
            }
            Ev::Restart { task, recover } => {
                let s = f.tasks.get_mut(task).expect("заведена выше");
                if *recover {
                    s.recoveries += 1;
                } else {
                    s.restarts += 1;
                }
            }
            Ev::Outcome { task, outcome } => {
                f.tasks.get_mut(task).expect("заведена выше").outcome = Some(outcome.clone());
            }
            Ev::Diff { task, add, del } => {
                let s = f.tasks.get_mut(task).expect("заведена выше");
                s.lines_added = *add;
                s.lines_deleted = *del;
            }
            Ev::Wake { why } => {
                wake = why.clone();
                *f.wakes.entry(why.clone()).or_default() += 1;
            }
            Ev::Wait { task, why, ms } => {
                let s = f.tasks.get_mut(task).expect("заведена выше");
                if why == "curator" {
                    s.time.curator += ms;
                }
            }
            Ev::Meta { .. } | Ev::Kind { .. } | Ev::Size { .. } | Ev::Redmine { .. } => {}
        }
    }
    // Открытые отрезки: идёт работа, ожидание или очередь — до сейчас; остальное закрыто последним событием.
    for mut sp in open.into_values() {
        if active(&sp.phase) && matches!(sp.wait.as_str(), "work" | "permitCurator" | "owner" | "queue") {
            sp.to = now.max(sp.from);
            f.spans.push(sp);
        }
    }
    // Переход на запасную: простой (сессия закрыта, очередь) вокруг него — ожидание failover,
    // до следующей работы.
    for (task, at) in failover_at {
        let mut idx: Vec<usize> = f.spans.iter().enumerate().filter(|(_, s)| s.task == task).map(|(i, _)| i).collect();
        idx.sort_by_key(|&i| f.spans[i].from);
        let Some(start) = idx.iter().position(|&i| f.spans[i].to >= at) else { continue };
        // Отрезок, в котором случилось переключение, и простой перед ним.
        let mut k = start;
        while k > 0 && matches!(f.spans[idx[k - 1]].wait.as_str(), "idle" | "queue") && matches!(f.spans[idx[k]].wait.as_str(), "idle" | "queue") {
            k -= 1;
        }
        for &i in &idx[k..] {
            if f.spans[i].wait == "work" {
                break;
            }
            if matches!(f.spans[i].wait.as_str(), "idle" | "queue") {
                f.spans[i].wait = "failover".into();
            }
        }
    }
    for sp in &f.spans {
        let ms = (sp.to - sp.from).max(0) as u64;
        let s = f.tasks.get_mut(&sp.task).expect("задача отрезка");
        if active(&sp.phase) {
            *s.phase_ms.entry(sp.phase.clone()).or_default() += ms;
            s.time.add(&sp.wait, ms);
        }
    }
    for s in f.tasks.values_mut() {
        s.time.work = s.time.work.saturating_sub(s.time.curator);
        s.model = s.by_model.iter().max_by_key(|(_, t)| t.total()).map(|(m, _)| m.clone());
        s.by_phase_model.sort_by(|a, b| phase_rank(&a.phase).cmp(&phase_rank(&b.phase)).then(b.tok.total().cmp(&a.tok.total())));
        s.spend.sort_by(|a, b| b.tok.cost.total_cmp(&a.tok.cost).then(b.tok.turns.cmp(&a.tok.turns)).then(phase_rank(&a.phase).cmp(&phase_rank(&b.phase))));
    }
    f
}

fn add_phase_model(rows: &mut Vec<PhaseModel>, phase: &str, t: &Turn) {
    match rows.iter_mut().find(|p| p.phase == phase && p.model == t.model) {
        Some(p) => p.tok.add(t),
        None => {
            let mut tok = Tok::default();
            tok.add(t);
            rows.push(PhaseModel { phase: phase.into(), model: t.model.clone(), tok });
        }
    }
}

fn phase_rank(p: &str) -> usize {
    ["planning", "running", "review", PHASE_REWORK, PHASE_GATE, "restart", "recover"].iter().position(|x| *x == p).unwrap_or(9)
}
