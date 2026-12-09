//! Траты всего приложения (Настройки → «Траты»): итог в $ за период, по проектам (задачи доски,
//! куратор, чаты вне доски, служебные вызовы), по моделям, по дням; экономия кэша промптов в $.
//!
//! Источники — журналы, которые уже пишутся:
//! - `metrics/<проект>.jsonl` — ходы задач доски (с ревьюером ворот) и куратора (`metrics/`);
//! - `metrics/other/<проект>.jsonl` — ходы вне доски: чаты панели (`metrics::on_turn`) и служебные
//!   вызовы модели через CLIProxy (`model_router::spend_as`; без проекта — [`APP_PID`]).
//!
//! Стоимость хода — как в статистике доски ([`CostSettings::turn_cost`]): настоящая (BotHub) → по
//! таблице «Цены моделей» → оценка Claude Code. Итог проекта за 24 ч / 7 / 30 дней поэтому совпадает
//! с окнами статистики его доски. Экономия кэша — по цене модели хода из таблицы
//! ([`Price::cache_saving`](super::prices::Price::cache_saving)); ходы без цены в таблице в неё не
//! входят и считаются отдельно.
//!
//! `GET /api/spend?days=7` (`0` — всё, что хранят журналы).

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{FixedOffset, Offset, TimeZone};
use serde::Serialize;

use super::metrics::{Ev, Rec, Turn, APP_PID, DAY_MS, HOUR_MS, KEEP_DAYS, PHASE_CHAT, PHASE_SERVICE};
use super::prices::{normalize, CostSettings};
use crate::app::AppState;
use crate::util::now_millis;

/// Части трат проекта: задачи доски, куратор, чаты вне доски, служебные вызовы.
pub const PART_TASKS: &str = "tasks";
pub const PART_CURATOR: &str = "curator";

/// Журналы одного проекта.
#[derive(Debug, Clone, Default)]
pub struct Source {
    pub pid: String,
    pub name: String,
    /// Журнал доски (`metrics/<проект>.jsonl`).
    pub board: Vec<Rec>,
    /// Журнал трат вне доски (`metrics/other/<проект>.jsonl`).
    pub other: Vec<Rec>,
}

/// Деньги и токены части трат.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Money {
    /// Потрачено, $ (ходы с ценой).
    pub cost: f64,
    /// Из `cost` — настоящая стоимость провайдера.
    pub exact: f64,
    pub turns: u64,
    /// Все токены: вход, выход, чтение и запись кэша.
    pub tokens: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Экономия кэша промптов, $ (ходы с ценой модели в таблице).
    pub saving: f64,
    /// Во что обошлись бы те же ходы без кэша, $ (по таблице): база для доли экономии.
    pub no_cache: f64,
    /// `saving / no_cache`; `None` — ходов с ценой нет.
    pub saving_share: Option<f64>,
    /// Ходы без цены вовсе (ни настоящей, ни по таблице, ни оценки) — не в `cost`.
    pub unpriced_turns: u64,
    pub unpriced_tokens: u64,
    /// Ходы, у модели которых нет цены в таблице: экономия кэша по ним не посчитана.
    pub unsaved_turns: u64,
    pub unsaved_tokens: u64,
}

fn tokens(t: &Turn) -> u64 {
    t.input + t.output + t.cache_read + t.cache_write
}

impl Money {
    pub fn add(&mut self, t: &Turn, prices: &CostSettings) {
        let n = tokens(t);
        self.turns += 1;
        self.tokens += n;
        self.cache_read += t.cache_read;
        self.cache_write += t.cache_write;
        match prices.turn_cost(t) {
            Some(c) => {
                self.cost += c;
                if t.real_cost.is_some() {
                    self.exact += c;
                }
            }
            None => {
                self.unpriced_turns += 1;
                self.unpriced_tokens += n;
            }
        }
        match prices.resolve(&t.model) {
            Some((p, _)) => {
                let saving = p.cache_saving(t);
                self.saving += saving;
                self.no_cache += p.cost(t) + saving;
            }
            None => {
                self.unsaved_turns += 1;
                self.unsaved_tokens += n;
            }
        }
    }

    pub fn merge(&mut self, o: &Money) {
        self.cost += o.cost;
        self.exact += o.exact;
        self.turns += o.turns;
        self.tokens += o.tokens;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.saving += o.saving;
        self.no_cache += o.no_cache;
        self.unpriced_turns += o.unpriced_turns;
        self.unpriced_tokens += o.unpriced_tokens;
        self.unsaved_turns += o.unsaved_turns;
        self.unsaved_tokens += o.unsaved_tokens;
    }

    fn finish(&mut self) {
        self.saving_share = (self.no_cache > 0.0).then(|| self.saving / self.no_cache);
    }
}

/// Часть трат проекта.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub money: Money,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSpend {
    pub pid: String,
    pub name: String,
    #[serde(flatten)]
    pub money: Money,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSpend {
    pub model: String,
    #[serde(flatten)]
    pub money: Money,
}

/// Отрезок графика: день (час — у периода 24 ч).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    /// Начало отрезка, мс.
    pub start: i64,
    /// «09.12» или «14:00».
    pub label: String,
    pub cost: f64,
    pub saving: f64,
    /// Траты по проекту и по модели, $.
    pub by_project: BTreeMap<String, f64>,
    pub by_model: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spend {
    /// Период в днях; `0` — всё время.
    pub days: i64,
    pub now: i64,
    pub total: Money,
    pub projects: Vec<ProjectSpend>,
    pub models: Vec<ModelSpend>,
    pub series: Vec<Bucket>,
    /// Отрезки графика — часы (иначе дни).
    pub hourly: bool,
    /// Первая запись трат вне доски (чаты, служебные вызовы), мс: раньше их не писали.
    pub other_since: Option<i64>,
    /// Сколько дней хранит журнал после сжатия.
    pub keep_days: i64,
    pub usd_rub: Option<f64>,
}

/// Подпись части трат.
pub fn part_label(key: &str) -> String {
    match key {
        PART_TASKS => "Задачи".into(),
        PART_CURATOR => "Куратор".into(),
        PHASE_CHAT => "Чаты вне доски".into(),
        PHASE_SERVICE => "Служебные вызовы".into(),
        _ => crate::ext::SPEND_KINDS.iter().find(|(k, _)| *k == key).map_or_else(|| format!("Прочее: {key}"), |(_, l)| l.to_string()),
    }
}

/// Часть трат хода: журнал доски — задача или куратор; вне доски — этап до `/` (`service/brief` → `service`).
fn part_of(t: &Turn, board: bool) -> &str {
    if board {
        if t.task.is_some() {
            PART_TASKS
        } else {
            PART_CURATOR
        }
    } else {
        t.phase.split('/').next().filter(|p| !p.is_empty()).unwrap_or(PHASE_SERVICE)
    }
}

fn part_order(key: &str) -> usize {
    [PART_TASKS, PART_CURATOR, PHASE_CHAT, PHASE_SERVICE].iter().position(|k| *k == key).unwrap_or(9)
}

/// Имя модели в разбивке: как для цены (без маршрута, `[1m]`, даты снимка).
fn model_key(model: &str) -> String {
    let m = normalize(model);
    if m.is_empty() {
        "—".into()
    } else {
        m
    }
}

/// Отрезки графика за период: часы у 24 ч, иначе дни (по местному времени `tz`).
struct Axis {
    hourly: bool,
    tz: FixedOffset,
    first: i64,
    buckets: Vec<Bucket>,
}

impl Axis {
    fn new(from: i64, now: i64, hourly: bool, tz: FixedOffset) -> Axis {
        let step = if hourly { HOUR_MS } else { DAY_MS };
        let first = Self::floor(from, hourly, tz);
        let mut buckets = Vec::new();
        let mut at = first;
        while at <= now {
            let local = tz.timestamp_millis_opt(at).single().unwrap_or_default();
            let label = if hourly { local.format("%H:00").to_string() } else { local.format("%d.%m").to_string() };
            buckets.push(Bucket { start: at, label, ..Bucket::default() });
            at += step;
        }
        Axis { hourly, tz, first, buckets }
    }

    /// Начало часа или местных суток.
    fn floor(t: i64, hourly: bool, tz: FixedOffset) -> i64 {
        let off = tz.fix().local_minus_utc() as i64 * 1000;
        let step = if hourly { HOUR_MS } else { DAY_MS };
        (t + off).div_euclid(step) * step - off
    }

    fn at(&mut self, t: i64) -> Option<&mut Bucket> {
        let step = if self.hourly { HOUR_MS } else { DAY_MS };
        let i = (Self::floor(t, self.hourly, self.tz) - self.first).div_euclid(step);
        // Ход в начале окна раньше первого часа — в первый отрезок.
        let i = usize::try_from(i.max(0)).ok()?;
        self.buckets.get_mut(i)
    }
}

/// Сводка трат за `days` дней до `now` (`0` — всё время).
pub fn spend_of(sources: &[Source], prices: &CostSettings, days: i64, now: i64, tz: FixedOffset) -> Spend {
    let since = (days > 0).then(|| now - days * DAY_MS);
    let in_window = |r: &&Rec| since.is_none_or(|s| r.t >= s);
    let turns = |recs: &'_ [Rec]| -> Vec<(i64, Turn)> {
        recs.iter().filter(in_window).filter_map(|r| if let Ev::Turn(t) = &r.ev { Some((r.t, t.clone())) } else { None }).collect()
    };
    let other_since = sources.iter().flat_map(|s| s.other.iter()).filter(|r| matches!(r.ev, Ev::Turn(_))).map(|r| r.t).min();

    // Ходы: (проект, из журнала доски, время, ход).
    let mut all: Vec<(usize, bool, i64, Turn)> = Vec::new();
    for (i, s) in sources.iter().enumerate() {
        all.extend(turns(&s.board).into_iter().map(|(t, turn)| (i, true, t, turn)));
        all.extend(turns(&s.other).into_iter().map(|(t, turn)| (i, false, t, turn)));
    }
    let start = since.or_else(|| all.iter().map(|x| x.2).min()).unwrap_or(now);
    let mut axis = Axis::new(start, now, days == 1, tz);

    let mut total = Money::default();
    let mut projects: BTreeMap<usize, (Money, HashMap<String, Money>)> = BTreeMap::new();
    let mut models: BTreeMap<String, Money> = BTreeMap::new();
    for (i, board, t, turn) in &all {
        let mut one = Money::default();
        one.add(turn, prices);
        total.merge(&one);
        let (pm, parts) = projects.entry(*i).or_default();
        pm.merge(&one);
        parts.entry(part_of(turn, *board).to_string()).or_default().merge(&one);
        let model = model_key(&turn.model);
        models.entry(model.clone()).or_default().merge(&one);
        if let Some(b) = axis.at(*t) {
            b.cost += one.cost;
            b.saving += one.saving;
            *b.by_project.entry(sources[*i].pid.clone()).or_default() += one.cost;
            *b.by_model.entry(model).or_default() += one.cost;
        }
    }

    total.finish();
    let mut projects: Vec<ProjectSpend> = projects
        .into_iter()
        .map(|(i, (mut money, parts))| {
            money.finish();
            let mut parts: Vec<Part> = parts
                .into_iter()
                .map(|(key, mut money)| {
                    money.finish();
                    Part { label: part_label(&key), key, money }
                })
                .collect();
            parts.sort_by(|a, b| part_order(&a.key).cmp(&part_order(&b.key)).then_with(|| a.key.cmp(&b.key)));
            ProjectSpend { pid: sources[i].pid.clone(), name: sources[i].name.clone(), money, parts }
        })
        .collect();
    projects.sort_by(|a, b| b.money.cost.total_cmp(&a.money.cost).then_with(|| a.name.cmp(&b.name)));
    let mut models: Vec<ModelSpend> = models
        .into_iter()
        .map(|(model, mut money)| {
            money.finish();
            ModelSpend { model, money }
        })
        .collect();
    models.sort_by(|a, b| b.money.cost.total_cmp(&a.money.cost).then_with(|| a.model.cmp(&b.model)));

    Spend {
        days: days.max(0),
        now,
        total,
        projects,
        models,
        hourly: axis.hourly,
        series: axis.buckets,
        other_since,
        keep_days: KEEP_DAYS,
        usd_rub: prices.rate(),
    }
}

/// Имя проекта по имени файла журнала: проект из настроек, [`APP_PID`] — «Без проекта», иначе как есть
/// (проект убран из настроек).
fn project_names(desk: &crate::Desk) -> HashMap<String, (String, String)> {
    let cfg = desk.config();
    let mut out: HashMap<String, (String, String)> =
        cfg.all_projects().map(|p| (super::metrics::safe(&p.id), (p.id.clone(), if p.name.is_empty() { p.id.clone() } else { p.name.clone() }))).collect();
    out.insert(APP_PID.into(), (APP_PID.into(), "Без проекта".into()));
    out
}

/// Журналы всех проектов на диске.
pub fn sources(desk: &crate::Desk) -> Vec<Source> {
    let names = project_names(desk);
    let (board, other) = desk.board.metrics.journals();
    let mut by: BTreeMap<String, Source> = BTreeMap::new();
    for stem in board.iter().chain(&other) {
        let (pid, name) = names.get(stem).cloned().unwrap_or_else(|| (stem.clone(), stem.clone()));
        by.entry(stem.clone()).or_insert(Source { pid, name, ..Source::default() });
    }
    for s in by.values_mut() {
        if board.contains(&super::metrics::safe(&s.pid)) {
            s.board = desk.board.metrics.snapshot(&s.pid);
        }
        if other.contains(&super::metrics::safe(&s.pid)) {
            s.other = desk.board.metrics.snapshot_other(&s.pid);
        }
    }
    by.into_values().collect()
}

/// `GET /api/spend?days=7` — `days`: 1, 7, 30 или 0 (всё время).
async fn route(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let days = q.get("days").and_then(|d| d.parse::<i64>().ok()).unwrap_or(7).clamp(0, 3650);
    let tz = chrono::Local::now().offset().fix();
    let prices = desk.board.metrics.cost();
    let spend = tokio::task::spawn_blocking(move || spend_of(&sources(&desk), &prices, days, now_millis(), tz)).await.unwrap_or_default();
    Json(spend).into_response()
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/spend", get(route))
}

#[cfg(test)]
#[path = "spend_tests.rs"]
mod tests;
