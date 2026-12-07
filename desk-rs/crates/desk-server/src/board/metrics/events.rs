//! События журнала и их получение: из записи доски, строки диффа.

use super::*;

// ---------- события ----------

/// Строка журнала: время (мс) и событие.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rec {
    pub t: i64,
    #[serde(flatten)]
    pub ev: Ev,
}

/// Ход сессии доски.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Turn {
    /// Задача; `None` — ход куратора.
    pub task: Option<String>,
    /// Этап задачи во время хода (`planning`, `running`, `review`) или `curator`.
    pub phase: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Оценка Claude Code, $; `None` — цены нет (модели других провайдеров). В сводках — стоимость
    /// по таблице цен (`prices.rs`) или настоящая.
    pub cost: Option<f64>,
    pub ms: u64,
    pub error: bool,
    /// Сессия панели (кэш промптов по сессиям).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Настоящая стоимость хода от провайдера, $ (BotHub `usage.cost`), записана в момент хода.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub real_cost: Option<f64>,
    /// В сводке: `cost` — настоящая («точно»), а не оценка.
    #[serde(skip)]
    pub exact: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "camelCase")]
pub enum Ev {
    Turn(Turn),
    /// Этап и статус фазы задачи; `wait` — во что идёт время: `work`, `permitCurator`, `owner`,
    /// `queue`, `idle`.
    State { task: String, phase: String, ps: String, wait: String },
    /// Агент перешёл на другую модель; `failover` — на запасную (`failover.rs`).
    Model { task: String, model: String, failover: bool },
    /// Возврат на доработку ([`RET_SELF_REVIEW`], [`RET_CHECK`], [`RET_REVIEW`], [`RET_MERGE`]).
    Ret { task: String, why: String, #[serde(default)] note: String },
    /// Перезапуск после перезапуска панели или подъём после сбоя (`recover`).
    Restart { task: String, recover: bool },
    /// `done`, `cancelled`, `failed` (автопуть встал); последний итог — итог задачи.
    Outcome { task: String, outcome: String },
    /// Строки диффа ветки задачи против рабочей (последний замер).
    Diff { task: String, add: u64, del: u64 },
    /// Пробуждение куратора ([`WAKE_AUTO`], [`WAKE_EVENT`], [`WAKE_OWNER`]).
    Wake { why: String },
    /// Ожидание вне фазы: `curator` — агент ждал ответа в `ask_curator`.
    Wait { task: String, why: String, ms: u64 },
    /// Номер и заголовок задачи.
    Meta { task: String, number: u64, title: String },
    /// Вид задачи (для маршрутизатора моделей).
    Kind { task: String, kind: String },
    /// Размер задачи S/M/L по оценке агента на Planning (`budget.rs`).
    Size { task: String, size: String },
    /// Запись владельца в Redmine (`redmine_actions.rs`): `status` — статус, `create` — новая задача.
    Redmine {
        issue: i64,
        action: String,
        /// Поля записи сборки владельца ([`crate::ext::RedmineEvExt`]).
        #[serde(flatten)]
        ext: crate::ext::RedmineEvExt,
    },
}

impl Ev {
    pub(super) fn task(&self) -> Option<&str> {
        match self {
            Ev::Turn(t) => t.task.as_deref(),
            Ev::State { task, .. }
            | Ev::Model { task, .. }
            | Ev::Ret { task, .. }
            | Ev::Restart { task, .. }
            | Ev::Outcome { task, .. }
            | Ev::Diff { task, .. }
            | Ev::Wait { task, .. }
            | Ev::Meta { task, .. }
            | Ev::Kind { task, .. }
            | Ev::Size { task, .. } => Some(task),
            Ev::Wake { .. } | Ev::Redmine { .. } => None,
        }
    }
}

/// cache_read / (input + cache_read + cache_write).
pub fn cache_ratio(input: u64, read: u64, write: u64) -> Option<f64> {
    let all = input + read + write;
    (all > 0).then(|| read as f64 / all as f64)
}

/// Во что идёт время задачи в этом статусе фазы.
pub fn wait_of(t: &Task) -> &'static str {
    match t.phase_status.as_deref() {
        Some("working") => "work",
        Some("queued") => "queue",
        Some("blocked") if t.blocked_reason.as_deref().is_some_and(|r| r.starts_with("ждёт куратора")) => "permitCurator",
        Some("blocked") => "owner",
        _ => "idle",
    }
}

pub(super) fn active(status: &str) -> bool {
    matches!(status, "planning" | "running" | "review")
}

/// События из записи доски: что поменялось в задачах между `old` и `new`.
pub fn changes(old: &BoardFile, new: &BoardFile, now: i64) -> Vec<Rec> {
    let mut out = Vec::new();
    let mut push = |ev: Ev| out.push(Rec { t: now, ev });
    for n in &new.tasks {
        let o = old.task(&n.id);
        if o.is_none_or(|o| o.title != n.title || o.number != n.number) {
            push(Ev::Meta { task: n.id.clone(), number: n.number, title: n.title.clone() });
        }
        fn state(t: &Task) -> (&str, &str, &'static str) {
            (&t.status, t.phase_status.as_deref().unwrap_or_default(), wait_of(t))
        }
        if o.map(state) != Some(state(n)) && (o.is_some() || n.status != "backlog") {
            push(Ev::State { task: n.id.clone(), phase: n.status.clone(), ps: n.phase_status.clone().unwrap_or_default(), wait: wait_of(n).into() });
        }
        let Some(o) = o else { continue };
        fn model(t: &Task) -> Option<&str> {
            t.failover_model.as_deref().or(t.launched_model.as_deref()).filter(|m| !m.is_empty())
        }
        let was = model(o);
        if let Some(m) = model(n).filter(|m| was != Some(m)) {
            let failover = n.failover_model.is_some() && n.failover_model != o.failover_model;
            // Первый запуск — не смена модели.
            if was.is_some() || failover {
                push(Ev::Model { task: n.id.clone(), model: m.into(), failover });
            }
        }
        // Новые записи истории — после последней прежней.
        let from = match o.history.last() {
            Some(last) => n.history.iter().rposition(|h| h == last).map_or(0, |i| i + 1),
            None => 0,
        };
        for h in &n.history[from.min(n.history.len())..] {
            match h.kind.as_str() {
                "restart" => push(Ev::Restart { task: n.id.clone(), recover: false }),
                "recover" => push(Ev::Restart { task: n.id.clone(), recover: true }),
                "cancel" => push(Ev::Outcome { task: n.id.clone(), outcome: "cancelled".into() }),
                _ => {}
            }
        }
        if n.status == "done" && o.status != "done" {
            push(Ev::Outcome { task: n.id.clone(), outcome: "done".into() });
        }
    }
    for o in &old.tasks {
        if new.task(&o.id).is_none() && active(&o.status) {
            push(Ev::Outcome { task: o.id.clone(), outcome: "cancelled".into() });
        }
    }
    out
}

/// Задачи, у которых стоит замерить дифф: дошли до Review или Done (репозиторий, база, ветка).
pub fn diff_jobs(old: &BoardFile, new: &BoardFile) -> Vec<(String, String, String, String)> {
    new.tasks
        .iter()
        .filter(|n| matches!(n.status.as_str(), "review" | "done") && old.task(&n.id).is_some_and(|o| o.status != n.status))
        .filter_map(|n| Some((n.id.clone(), n.repo.clone()?, n.base_branch.clone()?, n.branch.clone()?)))
        .collect()
}

/// Строки `git diff --numstat base...branch`: (добавлено, удалено).
pub async fn diff_lines(repo: &Path, base: &str, branch: &str) -> Option<(u64, u64)> {
    let out = super::super::gitops::git(repo, &["diff", "--numstat", &format!("{base}...{branch}")]).await.ok()?;
    Some(parse_numstat(&out))
}

pub fn parse_numstat(out: &str) -> (u64, u64) {
    out.lines().fold((0, 0), |(a, d), l| {
        let mut it = l.split('\t');
        let n = |s: Option<&str>| s.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        (a + n(it.next()), d + n(it.next()))
    })
}
