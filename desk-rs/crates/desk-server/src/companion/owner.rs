//! Память о хозяине: факты, которые куратор узнал о владельце (имя, предпочтения, планы, даты).
//!
//! Второго хранилища нет: факты — раздел «## О хозяине» в записках куратора проекта
//! (`DATA_DIR/projects/<проект>/curator-state.md`, `board/memory.rs`), по строке «- факт». Куратор
//! пишет их сам (`update_state`, раздел `owner`), владелец видит и правит в «Вид → Что я о тебе
//! помню» (`GET/POST/DELETE /api/companion/memory`).
//!
//! Включённый компаньон кладёт несколько уместных фактов в блок «[КОМПАНЬОН]» в начале хода куратора
//! ([`turn_line`], с пределом длины), веб-инициатива иногда вспоминает факт («как прошло…?»).
//!
//! Факты — личные данные: текст фактов не пишется ни в лог (`tracing`), ни в журнал доски, а
//! `desk-rs/scripts/private_check.py` не пускает их в сборки для передачи.

use std::sync::LazyLock;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::Json;
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::{ApiError, AppState};
use crate::board::memory::Agent;
use crate::types::DeskEvent;
use crate::Desk;

/// Заголовок раздела в записках куратора.
pub const TITLE: &str = "О хозяине";
/// Ключ раздела для `update_state`.
pub const KEY: &str = "owner";
/// Длиннее факт не храним (символов).
pub const MAX_FACT: usize = 300;
/// Больше фактов в одном проекте не храним: куратор должен убрать старые.
pub const MAX_FACTS: usize = 60;
/// Предел фактов в блоке «[КОМПАНЬОН]»: штук и символов (сам текст фактов, без подписи).
pub const TURN_FACTS: usize = 5;
pub const TURN_CHARS: usize = 400;
/// Факт в блоке хода длиннее — обрезается.
const TURN_FACT_CHARS: usize = 120;
/// Дата ближе стольких дней — «уместна» сейчас (событие скоро или недавно было).
pub const NEAR_DAYS: i64 = 7;

/// Раздел `owner` (или заголовок «О хозяине», его начало) — да.
pub fn is_section(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    n == KEY || n == TITLE.to_lowercase() || (n.chars().count() >= 3 && TITLE.to_lowercase().starts_with(&n))
}

/// Строка → факт: без маркера списка и лишних пробелов, не длиннее [`MAX_FACT`].
fn clean(line: &str) -> Option<String> {
    let t = line.trim();
    let t = t.trim_start_matches(['-', '*', '•', '–', '—']).trim();
    if t.is_empty() {
        return None;
    }
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(t.chars().take(MAX_FACT).collect())
}

/// Факты из текста раздела (по строке, без повторов).
pub fn parse(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in body.lines().filter_map(clean) {
        if !out.iter().any(|o| o.to_lowercase() == f.to_lowercase()) {
            out.push(f);
        }
    }
    out
}

/// Текст раздела из фактов.
pub fn render(facts: &[String]) -> String {
    facts.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")
}

/// Факты из записок куратора целиком.
pub fn from_state(state: &str) -> Vec<String> {
    crate::board::memory::parse(state).into_iter().find(|(h, _)| h.eq_ignore_ascii_case(TITLE)).map(|(_, b)| parse(&b)).unwrap_or_default()
}

/// Факты куратора проекта.
pub fn facts(desk: &Desk, pid: &str) -> Vec<String> {
    from_state(&desk.board.memory.state(pid, &Agent::Curator))
}

/// Новый текст раздела по `update_state` куратора (`append` — дописать к старым). Ошибка — фактов
/// больше [`MAX_FACTS`] (ничего не меняется: куратор уберёт старые сам).
pub fn merged(old: &str, content: &str, append: bool) -> Result<String, String> {
    let mut all = if append { parse(old) } else { Vec::new() };
    for f in parse(content) {
        if !all.iter().any(|o| o.to_lowercase() == f.to_lowercase()) {
            all.push(f);
        }
    }
    if all.len() > MAX_FACTS {
        return Err(format!("Too many owner facts ({} > {MAX_FACTS}): rewrite the section without outdated ones (mode replace)", all.len()));
    }
    Ok(render(&all))
}

const MONTHS: [&str; 12] = ["январ", "феврал", "март", "апрел", "ма", "июн", "июл", "август", "сентябр", "октябр", "ноябр", "декабр"];

static NUM_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^\d.])(\d{1,2})\.(\d{1,2})(?:\.(\d{4}|\d{2}))?(?:$|[^\d.]|\.(?:\s|$))").expect("regex"));
static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4})-(\d{2})-(\d{2})\b").expect("regex"));
static WORD_DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(\d{1,2})\s+(января|февраля|марта|апреля|мая|июня|июля|августа|сентября|октября|ноября|декабря)(?:\s+(\d{4}))?").expect("regex"));

/// День и месяц (и год, если указан) → дата; без года — ближайшее к `today` повторение (дни рождения).
fn resolve(day: u32, month: u32, year: Option<i32>, today: NaiveDate) -> Option<NaiveDate> {
    if let Some(y) = year {
        return NaiveDate::from_ymd_opt(y, month, day);
    }
    [today.year() - 1, today.year(), today.year() + 1].into_iter().filter_map(|y| NaiveDate::from_ymd_opt(y, month, day)).min_by_key(|d| (*d - today).num_days().abs())
}

/// Дата в тексте факта: «20.12», «20.12.2026», «2026-12-20», «20 декабря». Нет — `None`.
pub fn date_of(fact: &str, today: NaiveDate) -> Option<NaiveDate> {
    if let Some(c) = ISO_DATE.captures(fact) {
        return NaiveDate::from_ymd_opt(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?);
    }
    if let Some(c) = WORD_DATE.captures(fact) {
        let w = c[2].to_lowercase();
        let month = MONTHS.iter().position(|m| w.starts_with(m))? as u32 + 1;
        return resolve(c[1].parse().ok()?, month, c.get(3).and_then(|y| y.as_str().parse().ok()), today);
    }
    let c = NUM_DATE.captures(fact)?;
    let (day, month): (u32, u32) = (c[1].parse().ok()?, c[2].parse().ok()?);
    if !(1..=31).contains(&day) || !(1..=12).contains(&month) {
        return None;
    }
    let year = c.get(3).and_then(|y| y.as_str().parse::<i32>().ok()).map(|y| if y < 100 { 2000 + y } else { y });
    resolve(day, month, year, today)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>().trim_end())
    }
}

/// Уместные факты для хода: сначала с близкой датой (по близости), потом первый (обычно имя),
/// потом новые с конца. Не больше [`TURN_FACTS`] и [`TURN_CHARS`] символов текста.
pub fn pick(facts: &[String], today: NaiveDate) -> Vec<String> {
    pick_about(facts, today, &[])
}

/// [`pick`], но первыми — факты `related` (номера, близкие по смыслу к теме разговора, `crate::embed`).
pub fn pick_about(facts: &[String], today: NaiveDate, related: &[usize]) -> Vec<String> {
    let mut near: Vec<(i64, usize)> = facts.iter().enumerate().filter_map(|(i, f)| date_of(f, today).map(|d| ((d - today).num_days(), i))).filter(|(d, _)| d.abs() <= NEAR_DAYS).collect();
    near.sort_by_key(|(d, _)| (d.abs(), *d));
    let mut order: Vec<(usize, Option<i64>)> = Vec::new();
    for &i in related.iter().filter(|i| **i < facts.len()) {
        order.push((i, near.iter().find(|(_, j)| *j == i).map(|(d, _)| *d)));
    }
    for (d, i) in &near {
        if !order.iter().any(|(j, _)| j == i) {
            order.push((*i, Some(*d)));
        }
    }
    for i in std::iter::once(0).chain((1..facts.len()).rev()) {
        if i < facts.len() && !order.iter().any(|(j, _)| *j == i) {
            order.push((i, None));
        }
    }
    let mut out = Vec::new();
    let mut used = 0;
    for (i, days) in order {
        if out.len() >= TURN_FACTS {
            break;
        }
        let when = match days {
            Some(0) => " (today)".to_string(),
            Some(1) => " (tomorrow)".to_string(),
            Some(-1) => " (yesterday)".to_string(),
            Some(d) if d > 0 => format!(" (in {d} days)"),
            Some(d) => format!(" ({} days ago)", -d),
            None => String::new(),
        };
        let f = format!("{}{when}", clip(&facts[i], TURN_FACT_CHARS));
        let n = f.chars().count();
        if used + n > TURN_CHARS {
            continue;
        }
        used += n;
        out.push(f);
    }
    out
}

/// Строка фактов для блока «[КОМПАНЬОН]»; фактов нет — `None`.
pub fn turn_line(facts: &[String], today: NaiveDate) -> Option<String> {
    turn_line_about(facts, today, &[])
}

/// [`turn_line`] с фактами по теме первыми ([`pick_about`]).
pub fn turn_line_about(facts: &[String], today: NaiveDate, related: &[usize]) -> Option<String> {
    let picked = pick_about(facts, today, related);
    if picked.is_empty() {
        return None;
    }
    Some(format!("Owner facts (your notes, section owner; lean on one when it fits, do not recite): {}.", picked.join("; ")))
}

/// Записать факты проекта (раздел целиком; пусто — раздела нет).
fn write(desk: &Desk, pid: &str, facts: &[String]) -> Result<(), ApiError> {
    desk.board
        .memory
        .edit_state(pid, &Agent::Curator, Some("owner"), |secs| {
            secs.retain(|(h, _)| !h.eq_ignore_ascii_case(TITLE));
            if !facts.is_empty() {
                secs.push((TITLE.to_string(), render(facts)));
            }
        })
        .map_err(|e| ApiError::new(500, format!("Записки куратора не записаны: {e}")))
}

fn view(desk: &Desk) -> Value {
    let today = chrono::Local::now().date_naive();
    let projects: Vec<Value> = desk
        .config()
        .all_projects()
        .map(|p| {
            let facts: Vec<Value> = facts(desk, &p.id).into_iter().map(|f| json!({ "date": date_of(&f, today).map(|d| d.to_string()), "text": f })).collect();
            json!({ "id": p.id, "name": p.name, "facts": facts })
        })
        .collect();
    let total: usize = projects.iter().map(|p| p["facts"].as_array().map_or(0, Vec::len)).sum();
    json!({ "projects": projects, "total": total, "maxFact": MAX_FACT, "maxFacts": MAX_FACTS })
}

/// `GET /api/companion/memory` — факты о хозяине по проектам: `{ projects: [{ id, name, facts: [{ text, date }] }], total }`.
pub async fn route_get(State(desk): State<AppState>) -> Json<Value> {
    Json(view(&desk))
}

#[derive(Deserialize)]
struct Edit {
    project: String,
    /// Номер факта; нет — добавить новый.
    index: Option<usize>,
    /// Прежний текст факта (защита от правки устаревшего списка).
    #[serde(default)]
    old: Option<String>,
    /// Новый текст; пусто — удалить.
    #[serde(default)]
    text: String,
}

/// `POST /api/companion/memory` — `{ project, index?, old?, text }`: правка факта (`text` пусто —
/// удалить), без `index` — добавить. Ответ — как у `GET`.
pub async fn route_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let e: Edit = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    if desk.config().project(&e.project).is_none() {
        return Err(ApiError::new(404, format!("Проекта «{}» нет", e.project)));
    }
    let text = clean(&e.text.replace('\n', " "));
    let mut all = facts(&desk, &e.project);
    match e.index {
        Some(i) => {
            if i >= all.len() || e.old.as_deref().is_some_and(|o| clean(o).as_deref() != Some(all[i].as_str())) {
                return Err(ApiError::new(409, "Список фактов изменился — обновите страницу"));
            }
            match text {
                Some(t) => all[i] = t,
                None => {
                    all.remove(i);
                }
            }
        }
        None => {
            let t = text.ok_or_else(|| ApiError::new(400, "Пустой факт"))?;
            if all.len() >= MAX_FACTS {
                return Err(ApiError::new(400, format!("Фактов не больше {MAX_FACTS}")));
            }
            if !all.iter().any(|o| o.to_lowercase() == t.to_lowercase()) {
                all.push(t);
            }
        }
    }
    write(&desk, &e.project, &all)?;
    tracing::info!("компаньон: владелец поправил память о себе (проект {}, фактов {})", e.project, all.len());
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(&desk)))
}

#[derive(Deserialize)]
pub struct ForgetQuery {
    project: Option<String>,
}

/// `DELETE /api/companion/memory[?project=]` — «Забыть всё»: факты всех проектов (или одного).
pub async fn route_delete(State(desk): State<AppState>, Query(q): Query<ForgetQuery>) -> Result<Json<Value>, ApiError> {
    let pids: Vec<String> = match q.project {
        Some(p) if desk.config().project(&p).is_some() => vec![p],
        Some(p) => return Err(ApiError::new(404, format!("Проекта «{p}» нет"))),
        None => desk.config().project_ids(),
    };
    for pid in pids.iter().filter(|p| !facts(&desk, p).is_empty()) {
        write(&desk, pid, &[])?;
    }
    tracing::info!("компаньон: владелец попросил забыть всё о себе ({} пр.)", pids.len());
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(view(&desk)))
}
