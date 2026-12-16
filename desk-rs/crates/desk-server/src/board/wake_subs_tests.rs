//! Подписки и будильники куратора: совпадение событий, сроки повторов, пропуск во время хода,
//! один догоняющий раз после паузы, срабатывание и загрузка с диска.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, NaiveTime, TimeZone, Utc};
use serde_json::{json, Value};

use super::*;
use crate::board::memory::{MemoryStore, Plan, Step};
use crate::board::tests::{env_board, Env};
use crate::board::{autopilot, mcp, session, Caller, Role};
use crate::claude_api::SessionStatus;

fn utc(s: &str) -> DateTime<Utc> {
    parse_utc(s).unwrap()
}

/// Пятница, 11 декабря 2026, 10:00 UTC.
fn fri10() -> DateTime<Utc> {
    utc("2026-12-11T10:00:00Z")
}

fn hm(s: &str) -> NaiveTime {
    parse_hm(s).unwrap()
}

#[test]
fn daily_next_time_and_weekdays_only() {
    let now = fri10();
    assert_eq!(next_daily(hm("11:00"), false, &now), Some(utc("2026-12-11T11:00:00Z")), "сегодня, ещё не наступило");
    assert_eq!(next_daily(hm("09:00"), false, &now), Some(utc("2026-12-12T09:00:00Z")), "прошло — завтра (суббота)");
    assert_eq!(next_daily(hm("09:00"), true, &now), Some(utc("2026-12-14T09:00:00Z")), "по будням — понедельник");
    assert_eq!(next_daily(hm("10:00"), false, &now), Some(utc("2026-12-12T10:00:00Z")), "строго после");
    // Пояс панели: 09:00 по Москве (+3) — 06:00 UTC.
    let msk = chrono::FixedOffset::east_opt(3 * 3600).unwrap();
    let now_msk = msk.from_utc_datetime(&now.naive_utc());
    assert_eq!(next_daily(hm("09:00"), false, &now_msk), Some(utc("2026-12-12T06:00:00Z")));
    // Будильник daily: после срабатывания — следующий будний день.
    let a = Alarm { daily: Some("09:00".into()), weekdays: true, next: "2026-12-11T09:00:00Z".into(), ..Default::default() };
    assert_eq!(a.next_after(&now), Some(utc("2026-12-14T09:00:00Z")));
}

#[test]
fn every_next_time_skips_missed_ticks() {
    let a = Alarm { every: Some(30), next: "2026-12-11T10:00:00Z".into(), ..Default::default() };
    assert_eq!(a.next_after(&fri10()), Some(utc("2026-12-11T10:30:00Z")));
    assert_eq!(a.next_after(&utc("2026-12-11T09:00:00Z")), Some(utc("2026-12-11T10:00:00Z")), "ещё не наступил — он же");
    // Пропущены 10:00…11:30: следующий — первый после «сейчас», не каждый пропущенный.
    assert_eq!(a.next_after(&utc("2026-12-11T11:47:00Z")), Some(utc("2026-12-11T12:00:00Z")));
}

#[test]
fn args_parse_and_reject_short_repeat() {
    let now = fri10();
    let e = alarm_from_args(&json!({ "every": 10, "reason": "проверить CI" }), &now).unwrap_err().to_string();
    assert!(e.contains("30") && e.contains("wake_on") && e.contains("ci_run"), "{e}");
    assert!(alarm_from_args(&json!({ "every": 29.5, "reason": "x" }), &now).is_err());
    assert!(alarm_from_args(&json!({ "in_minutes": 5 }), &now).is_err(), "нужна причина");
    assert!(alarm_from_args(&json!({ "reason": "x" }), &now).is_err(), "нужно время");
    assert!(alarm_from_args(&json!({ "daily": "25:00", "reason": "x" }), &now).is_err());
    // Разовый: через N минут и «ЧЧ:ММ» — ближайшее.
    let a = alarm_from_args(&json!({ "in_minutes": 90, "reason": "вечером" }), &now).unwrap();
    assert_eq!((a.next.as_str(), a.recurring()), ("2026-12-11T11:30:00Z", false));
    let a = alarm_from_args(&json!({ "at": "09:30", "reason": "утром" }), &now).unwrap();
    assert_eq!(a.next, "2026-12-12T09:30:00Z");
    // every без until и times — сутки; daily — до отмены.
    let a = alarm_from_args(&json!({ "every": 60, "reason": "сводка" }), &now).unwrap();
    assert_eq!((a.every, a.next.as_str(), a.until.as_deref()), (Some(60), "2026-12-11T11:00:00Z", Some("2026-12-12T10:00:00Z")));
    let a = alarm_from_args(&json!({ "every": 60, "times": 3, "reason": "сводка" }), &now).unwrap();
    assert_eq!((a.until, a.times), (None, Some(3)));
    let a = alarm_from_args(&json!({ "daily": "09:00", "weekdays": true, "reason": "сводка доски" }), &now).unwrap();
    assert_eq!((a.next.as_str(), a.until, a.times, a.weekdays), ("2026-12-14T09:00:00Z", None, None, true));
}

#[test]
fn repeat_expires_by_until_and_times() {
    let now = utc("2026-12-11T12:00:00Z");
    let mut v = vec![Alarm { id: 1, every: Some(60), next: "2026-12-11T12:00:00Z".into(), until: Some("2026-12-11T12:30:00Z".into()), ..Default::default() }];
    settle(&mut v, &[1], Attempt::Fired, &now);
    assert!(v.is_empty(), "13:00 позже until — снят");
    let mut v = vec![Alarm { id: 2, every: Some(60), next: "2026-12-11T12:00:00Z".into(), times: Some(2), ..Default::default() }];
    settle(&mut v, &[2], Attempt::Fired, &now);
    assert_eq!((v[0].fired, v[0].next.as_str()), (1, "2026-12-11T13:00:00Z"));
    let later = utc("2026-12-11T13:00:00Z");
    settle(&mut v, &[2], Attempt::Fired, &later);
    assert!(v.is_empty(), "второй раз из двух — снят");
}

#[test]
fn tick_during_turn_skips_repeat_and_keeps_one_shot() {
    let now = utc("2026-12-11T12:00:05Z");
    let mut v = vec![
        Alarm { id: 1, every: Some(30), next: "2026-12-11T12:00:00Z".into(), ..Default::default() },
        Alarm { id: 2, next: "2026-12-11T12:00:00Z".into(), reason: "разовый".into(), ..Default::default() },
    ];
    assert_eq!(due(&v, now), vec![1, 2]);
    settle(&mut v, &[1, 2], Attempt::Busy, &now);
    assert_eq!((v[0].fired, v[0].next.as_str()), (0, "2026-12-11T12:30:00Z"), "повтор пропущен, не в очереди");
    assert_eq!(v[1].next, "2026-12-11T12:00:00Z", "разовый ждёт конца хода");
    assert_eq!(due(&v, now), vec![2]);
    settle(&mut v, &[2], Attempt::Fired, &now);
    assert_eq!(v.len(), 1, "разовый сработал — снят");
}

#[test]
fn only_one_catch_up_tick_after_pause() {
    let mut v = vec![Alarm { id: 1, every: Some(30), next: "2026-12-11T10:00:00Z".into(), ..Default::default() }];
    // Пауза с 10:00 до 12:10: попытки не будят и ничего не меняют.
    for t in ["2026-12-11T10:00:00Z", "2026-12-11T11:00:00Z", "2026-12-11T12:00:00Z"] {
        assert_eq!(due(&v, utc(t)), vec![1]);
        settle(&mut v, &[1], Attempt::Blocked, &utc(t));
    }
    assert_eq!((v[0].fired, v[0].next.as_str()), (0, "2026-12-11T10:00:00Z"));
    // Пауза снята: один догоняющий раз, дальше — по сетке, без пропущенных.
    let now = utc("2026-12-11T12:10:00Z");
    let ids = due(&v, now);
    settle(&mut v, &ids, Attempt::Fired, &now);
    assert_eq!((v[0].fired, v[0].next.as_str()), (1, "2026-12-11T12:30:00Z"));
    assert!(due(&v, now).is_empty());
}

fn step(id: u32, status: &str, text: &str) -> Step {
    Step { id, status: status.into(), text: text.into(), ..Default::default() }
}

#[test]
fn subscriptions_match_task_events_and_steps() {
    let sub = |id, task: u64, on: &str| Sub { id, task: Some(task), on: on.into(), ..Default::default() };
    let subs = vec![sub(1, 3, "done"), sub(2, 3, "report"), sub(3, 4, "status:review"), sub(4, 5, "any")];
    let ev = |number, status, kind| TaskEvent { number, status, kind };
    assert!(task_hits(&subs, &ev(3, "running", Wake::Info)).is_empty(), "#3 ещё не в Done");
    assert_eq!(task_hits(&subs, &ev(3, "running", Wake::Report)), vec![2]);
    assert_eq!(task_hits(&subs, &ev(3, "done", Wake::Info)), vec![1]);
    assert!(task_hits(&subs, &ev(4, "running", Wake::Info)).is_empty());
    assert_eq!(task_hits(&subs, &ev(4, "review", Wake::Info)), vec![3]);
    assert_eq!(task_hits(&subs, &ev(5, "planning", Wake::Info)), vec![4]);
    assert!(task_hits(&subs, &ev(6, "done", Wake::Info)).is_empty(), "чужая задача");
    // Пункт: все его задачи готовы; пропавший пункт — снять молча.
    let plan = Plan { steps: vec![step(1, "waiting", "две #1 ✓ #2 ●"), step(2, "waiting", "одна #3 ✓")], archive: vec![step(4, "done", "#9 ✓")], ..Default::default() };
    let on_step = |id, step| Sub { id, step: Some(step), on: "done".into(), ..Default::default() };
    assert_eq!(step_hits(&[on_step(10, 1), on_step(11, 2), on_step(12, 4), on_step(13, 99)], &plan), (vec![11, 12], vec![13]));
    // Неявная подписка: ждущий пункт с «#N ●» закрылся последней задачей.
    let before = Plan { steps: vec![step(1, "waiting", "две #1 ✓ #2 ●"), step(2, "todo", "свободный #5 ○"), step(3, "doing", "отдан #6 ●")], ..Default::default() };
    assert_eq!(implicit_steps(&before), vec![1, 3]);
    let after = Plan { steps: vec![step(3, "doing", "отдан #6 ●")], archive: vec![step(1, "done", "две #1 ✓ #2 ✓")], ..Default::default() };
    assert_eq!(implicit_hits(&[1, 3], &after), vec![1]);
}

#[test]
fn fallback_coverage() {
    let mut a = autopilot::AutoState::default();
    let s = Step { id: 2, status: "waiting".into(), text: "ждём".into(), note: Some("агент #7".into()), ..Default::default() };
    assert!(!covers(&a, &s));
    a.subs.push(Sub { id: 1, task: Some(7), on: "done".into(), ..Default::default() });
    assert!(covers(&a, &s), "подписка на задачу пункта");
    a.subs.clear();
    a.subs.push(Sub { id: 2, step: Some(2), on: "done".into(), ..Default::default() });
    assert!(covers(&a, &s), "подписка на пункт");
    a.subs.clear();
    a.alarms.push(Alarm { id: 3, next: "2030-01-01T00:00:00Z".into(), ..Default::default() });
    assert!(covers(&a, &s), "будильник");
}

// ---------- с панелью ----------

fn env() -> Env {
    env_board("merge", 3, json!({}), json!({}), json!({ "notifyDone": false, "curator": { "autoContinueSeconds": 3600 } }))
}

async fn tool(d: &Arc<Desk>, name: &str, args: Value) -> anyhow::Result<Value> {
    mcp::call(d, &Caller { project: "mega".into(), role: Role::Curator, chat: None }, name, &args).await
}

fn alarms_sent(e: &Env, sid: &str) -> Vec<String> {
    e.fake.sent_to(sid).into_iter().filter(|m| m.contains("Your alarm (wake_at) went off")).collect()
}

async fn wait_until(mut ok: impl FnMut() -> bool, ms: u64) -> bool {
    for _ in 0..ms / 50 {
        if ok() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ok()
}

/// Будильник: виден в get_state, срабатывает в срок с причиной и снимается; отмена по номеру;
/// записан на диск — новая панель (новое хранилище памяти) видит его.
#[tokio::test]
async fn alarm_fires_with_reason_lists_cancels_and_loads_from_disk() {
    let e = env();
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    let far = tool(&d, "wake_at", json!({ "at": "2099-01-01 10:00", "reason": "напомнить владельцу про отчёт" })).await.unwrap();
    assert!(far["added"].as_str().unwrap().contains("напомнить владельцу"), "{far}");
    let daily = tool(&d, "wake_at", json!({ "daily": "09:00", "weekdays": true, "reason": "сводка доски" })).await.unwrap();
    assert!(daily["added"].as_str().unwrap().contains("будний"), "{daily}");
    let st = tool(&d, "get_state", json!({})).await.unwrap();
    assert_eq!(st["wake"]["alarms"].as_array().unwrap().len(), 2, "{st}");
    // Перезапуск панели: память читается с диска заново.
    let fresh = MemoryStore::new(&d.paths.data_dir.join("projects"));
    let loaded = fresh.get("mega", &Agent::Curator).auto.alarms;
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[1].daily.as_deref(), Some("09:00"));
    assert!(loaded[0].reason.contains("про отчёт"));
    // Отмена.
    let id = loaded[0].id;
    tool(&d, "wake_at", json!({ "cancel": id })).await.unwrap();
    assert!(tool(&d, "wake_at", json!({ "cancel": id })).await.is_err());
    assert_eq!(d.board.memory.get("mega", &Agent::Curator).auto.alarms.len(), 1);
    // Скорый разовый будильник срабатывает сам (план пуст — будильнику не нужен).
    tool(&d, "wake_at", json!({ "in_minutes": 0.01, "reason": "проверить ночную задачу" })).await.unwrap();
    assert!(wait_until(|| !alarms_sent(&e, &cur.id).is_empty(), 4000).await, "{:?}", e.fake.sent_to(&cur.id));
    assert!(alarms_sent(&e, &cur.id)[0].contains("проверить ночную задачу"));
    let left = d.board.memory.get("mega", &Agent::Curator).auto.alarms;
    assert_eq!(left.len(), 1, "разовый снят, ежедневный остался: {left:?}");
}

/// Пауза не теряет будильник: сработает после её снятия. Повтор во время хода пропускается.
#[tokio::test]
async fn alarm_survives_pause_and_repeat_is_skipped_during_turn() {
    let e = env();
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    autopilot::set_paused(&d, "mega", true);
    tool(&d, "wake_at", json!({ "in_minutes": 0, "reason": "после паузы" })).await.unwrap();
    tick(&d, "mega").await;
    assert!(alarms_sent(&e, &cur.id).is_empty());
    assert_eq!(d.board.memory.get("mega", &Agent::Curator).auto.alarms.len(), 1, "на паузе будильник ждёт");
    autopilot::set_paused(&d, "mega", false);
    assert!(wait_until(|| !alarms_sent(&e, &cur.id).is_empty(), 3000).await);
    assert!(d.board.memory.get("mega", &Agent::Curator).auto.alarms.is_empty());
    // Ход куратора идёт: срок повтора пришёл — пропуск без очереди.
    let n = e.fake.sent_to(&cur.id).len();
    tool(&d, "wake_at", json!({ "every": 30, "reason": "сводка" })).await.unwrap();
    d.board.memory.update("mega", &Agent::Curator, |m| m.auto.alarms[0].next = store::now());
    e.fake.set_status(&cur.id, SessionStatus::Running);
    tick(&d, "mega").await;
    assert_eq!(e.fake.sent_to(&cur.id).len(), n);
    let a = d.board.memory.get("mega", &Agent::Curator).auto.alarms[0].clone();
    assert_eq!(a.fired, 0);
    assert!(parse_utc(&a.next).unwrap() > Utc::now() + chrono::Duration::minutes(29), "{a:?}");
}
