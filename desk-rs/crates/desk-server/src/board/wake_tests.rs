//! Пробуждение куратора событиями доски: ночной случай, сбор событий в одно сообщение, тишина без
//! событий, запасной таймер; режим actionable — информационное во входящие и пачкой к ходу,
//! подписки `wake_on` и неявная подписка ждущего пункта.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::Desk;

use super::autopilot;
use super::memory::Agent;
use super::tests::{commit_in_worktree, env_board, new_task, settle, sid, task, wait_task, Env};
use super::{engine, mcp, session, Caller, Role};

async fn tool(d: &Arc<Desk>, name: &str, args: Value) -> anyhow::Result<Value> {
    mcp::call(d, &Caller { project: "mega".into(), role: Role::Curator, chat: None }, name, &args).await
}

/// Настройки проекта `mega` в хранилище панели (`projects.json`).
fn project_settings(e: &Env, extra: Value) {
    let mut p = json!({ "id": "mega", "name": "Mega" });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(crate::project_store::store_file(dir), json!({ "projects": [p] }).to_string()).unwrap();
}

fn env(continue_secs: u64) -> Env {
    env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": true, "autoMergeRetries": 1, "notifyDone": false, "curator": { "autoContinueSeconds": continue_secs } }))
}

fn events_sent(e: &Env, sid: &str) -> Vec<String> {
    e.fake.sent_to(sid).into_iter().filter(|m| m.contains("Board events since the last turn")).collect()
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

/// Ночью: план куратора ждёт агента, суточный счёт — за вчера (на пределе), агент на автопути
/// долго работает и заканчивает. Раньше заметка «ход закончен» (без пробуждения) ложилась во
/// входящие, и куратор спал до «продолжи» владельца; теперь событие будит его само.
#[tokio::test]
async fn long_agent_finishing_at_night_wakes_curator() {
    let e = env(3600);
    // Режим all — прежнее поведение: «ход закончен» на автопути будит сам.
    project_settings(&e, json!({ "curatorWake": { "debounceSeconds": 1, "fallbackMinutes": 0, "mode": "all" } }));
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    let t = engine::create_task(&d, "mega", new_task("долгая")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let s = sid(&e, &t.id);
    e.fake.finish_turn(&s, "план: шаги");
    wait_task(&e, &t.id, |t| t.status == "running").await;
    tool(&d, "plan_set", json!({ "steps": ["Довести долгую задачу до слияния"] })).await.unwrap();
    tool(&d, "plan_step", json!({ "id": 1, "status": "waiting", "note": "ждём агента #1" })).await.unwrap();
    // Куратор закончил ход вечером: все пункты ждут — «продолжай» не будит.
    autopilot::on_turn_end(&d, "mega", "жду агента", 1, 0, true);
    d.board.memory.update("mega", &Agent::Curator, |m| {
        m.auto.day = "2000-01-01".into();
        m.auto.day_turns = 10_000;
        m.auto.wakes.clear();
    });
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let before = e.fake.sent_to(&cur.id).len();
    // Агент закончил работу ночью.
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    e.fake.finish_turn(&s, "сделано");
    assert!(wait_until(|| !events_sent(&e, &cur.id).is_empty(), 4000).await, "куратор не разбужен событием: {:?}", &e.fake.sent_to(&cur.id)[before..]);
    let m = events_sent(&e, &cur.id).remove(0);
    assert!(m.contains("ход закончен") && m.contains("сделано"), "{m}");
    assert_eq!(task(&e, &t.id).status, "review");
    // Новые сутки — счёт с нуля, пробуждение учтено.
    let a = d.board.memory.get("mega", &Agent::Curator).auto;
    assert_eq!((a.day_turns, a.wakes.len()), (1, 1), "{a:?}");
}

/// События за окно сбора — одним сообщением; заметка с пробуждением уходит всегда, без — только
/// при открытых пунктах; ничего не изменилось и всё ждёт — не будит.
#[tokio::test]
async fn events_are_debounced_and_quiet_board_does_not_wake() {
    let e = env(1);
    project_settings(&e, json!({ "curatorWake": { "debounceSeconds": 1, "fallbackMinutes": 0, "mode": "all" } }));
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    let a = engine::create_task(&d, "mega", new_task("первая")).await.unwrap();
    let b = engine::create_task(&d, "mega", new_task("вторая")).await.unwrap();
    // Плана нет — событие без пробуждения не будит (как раньше, во входящие).
    session::curator_note(&d, "mega", &a.id, "что-то случилось", false).await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(events_sent(&e, &cur.id).is_empty());
    assert!(d.board.get("mega").curator.inbox.iter().any(|n| n.text.contains("что-то случилось")));
    tool(&d, "plan_set", json!({ "steps": ["Две задачи #1 ● #2 ●"] })).await.unwrap();
    // Пункт отдан идущим задачам: после хода «продолжай» не будит.
    let n = e.fake.sent_to(&cur.id).len();
    autopilot::on_turn_end(&d, "mega", "отдал задачи", 1, 0, true);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(e.fake.sent_to(&cur.id).len(), n, "{:?}", e.fake.sent_to(&cur.id));
    assert!(autopilot::status(&d, "mega")["text"].as_str().unwrap().starts_with("ждёт:"));
    // Три события подряд — одно сообщение.
    session::curator_note(&d, "mega", &a.id, "фаза Planning закончена", false).await;
    session::curator_note(&d, "mega", &b.id, "фаза Planning закончена", false).await;
    session::curator_note(&d, "mega", &a.id, "отчёт агента: половина", true).await;
    assert_eq!(e.fake.sent_to(&cur.id).len(), n, "пока окно сбора — тихо");
    assert!(wait_until(|| e.fake.sent_to(&cur.id).len() > n, 2500).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = &e.fake.sent_to(&cur.id)[n..];
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("События доски (3)") && sent[0].contains("#1") && sent[0].contains("#2") && sent[0].contains("половина"), "{}", sent[0]);
}

/// Запасной таймер: тишина, а пункт ждёт агента, который не работает, — разбудить; агент работает —
/// не будить; на паузе — нет.
#[tokio::test]
async fn fallback_timer_wakes_stalled_curator_only() {
    let e = env(3600);
    project_settings(&e, json!({ "curatorWake": { "debounceSeconds": 1, "fallbackMinutes": 0.02 } }));
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    let t = engine::create_task(&d, "mega", new_task("одна")).await.unwrap();
    tool(&d, "plan_set", json!({ "steps": ["Довести задачу про одну до слияния"] })).await.unwrap();
    tool(&d, "plan_step", json!({ "id": 1, "status": "waiting", "note": "ждём агента #1" })).await.unwrap();
    // Агент работает: тишина нормальна.
    d.board.update_task("mega", &t.id, |x| {
        x.status = "running".into();
        x.phase_status = Some("working".into());
    })
    .unwrap();
    autopilot::on_turn_end(&d, "mega", "жду", 1, 0, true);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(events_sent(&e, &cur.id).is_empty(), "{:?}", e.fake.sent_to(&cur.id));
    assert_eq!(autopilot::stall_reason(&d, "mega"), None);
    // Фаза закончилась, а заметка потерялась (доска уже учтена в отпечатке): запасная проверка будит.
    d.board.update_task("mega", &t.id, |x| x.phase_status = Some("ready".into())).unwrap();
    autopilot::on_turn_end(&d, "mega", "жду", 1, 0, true);
    let why = autopilot::stall_reason(&d, "mega");
    assert!(why.as_deref().is_some_and(|r| r.contains("ни один агент")), "{why:?} {:?}", d.board.memory.get("mega", &Agent::Curator).plan);
    assert!(wait_until(|| !events_sent(&e, &cur.id).is_empty(), 4000).await);
    assert!(events_sent(&e, &cur.id)[0].contains("запасная проверка"));
    // Пункт отдан задаче (#1 ●), но ждёт вопроса владельцу (влить MR): не застой.
    tool(&d, "plan_update", json!({ "id": 1, "text": "Довести задачу #1 ● до слияния", "status": "waiting", "waiting_for": "owner", "question": "Влить MR?" })).await.unwrap();
    autopilot::on_turn_end(&d, "mega", "жду тебя", 1, 0, true);
    assert_eq!(autopilot::stall_reason(&d, "mega"), None);
    // На паузе запасной таймер молчит.
    let n = e.fake.sent_to(&cur.id).len();
    autopilot::set_paused(&d, "mega", true);
    autopilot::on_turn_end(&d, "mega", "жду", 1, 0, true);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(e.fake.sent_to(&cur.id).len(), n);
}

/// Режим actionable (по умолчанию): «ход закончен» на автопути при ждущем плане не будит, а ложится
/// во входящие и приходит пачкой с ближайшим ходом; вопрос агента будит, как раньше.
#[tokio::test]
async fn actionable_mode_holds_quiet_events_for_next_turn() {
    let e = env(3600);
    project_settings(&e, json!({ "curatorWake": { "debounceSeconds": 1, "fallbackMinutes": 0 } }));
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    let t = engine::create_task(&d, "mega", new_task("долгая")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let s = sid(&e, &t.id);
    tool(&d, "plan_set", json!({ "steps": ["Довести долгую задачу до слияния"] })).await.unwrap();
    tool(&d, "plan_step", json!({ "id": 1, "status": "waiting", "note": "ждём агента #1" })).await.unwrap();
    autopilot::on_turn_end(&d, "mega", "жду агента", 1, 0, true);
    let before = e.fake.sent_to(&cur.id).len();
    // План готов → Running (сама): автопуть, без хода куратора.
    e.fake.finish_turn(&s, "план: шаги");
    wait_task(&e, &t.id, |t| t.status == "running").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(e.fake.sent_to(&cur.id).len(), before, "тихие события не будят: {:?}", &e.fake.sent_to(&cur.id)[before..]);
    let inbox: Vec<String> = d.board.get("mega").curator.inbox.iter().map(|n| n.text.clone()).collect();
    assert!(inbox.iter().any(|n| n.contains("ход закончен")) && inbox.iter().any(|n| n.contains("Running (сама)")), "{inbox:?}");
    // Вопрос агента будит, и тихое приходит с ним пачкой; входящие пусты.
    session::curator_note(&d, "mega", &t.id, "вопрос агента: какой порт?", true).await;
    assert!(wait_until(|| e.fake.sent_to(&cur.id).len() > before, 3000).await);
    let m = e.fake.sent_to(&cur.id).last().unwrap().clone();
    assert!(m.contains("какой порт?") && m.contains("Quiet board events") && m.contains("Running (сама)"), "{m}");
    assert!(d.board.get("mega").curator.inbox.is_empty());
}

/// Подписка wake_on: отчёт #N будит куратора (без подписки — нет) и снимается; последняя готовая
/// задача ждущего пункта с «#N ●» будит его без подписки.
#[tokio::test]
async fn subscription_and_waiting_step_wake_curator() {
    let e = env(3600);
    project_settings(&e, json!({ "curatorWake": { "debounceSeconds": 1, "fallbackMinutes": 0 } }));
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    let a = engine::create_task(&d, "mega", new_task("первая")).await.unwrap();
    let b = engine::create_task(&d, "mega", new_task("вторая")).await.unwrap();
    let report = |id: String, text: &'static str| {
        let d = d.clone();
        async move { session::curator_note_files(&d, "mega", &id, text, super::wake::Wake::Report, &[]).await }
    };
    // Без подписки отчёт не будит.
    report(a.id.clone(), "отчёт агента: четверть").await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(events_sent(&e, &cur.id).is_empty());
    let r = tool(&d, "wake_on", json!({ "task": "#1", "on": "report", "why": "проверить половину" })).await.unwrap();
    assert!(r["added"].as_str().unwrap().contains("#1: отчёт"), "{r}");
    assert_eq!(tool(&d, "get_state", json!({})).await.unwrap()["wake"]["subscriptions"].as_array().unwrap().len(), 1);
    report(a.id.clone(), "отчёт агента: половина").await;
    assert!(wait_until(|| !events_sent(&e, &cur.id).is_empty(), 3000).await, "{:?}", e.fake.sent_to(&cur.id));
    let m = events_sent(&e, &cur.id).remove(0);
    assert!(m.contains("половина") && m.contains("разбудило") && m.contains("четверть"), "{m}");
    assert!(d.board.memory.get("mega", &Agent::Curator).auto.subs.is_empty(), "подписка снята");
    // Ждущий пункт с двумя задачами: первая в Done — тихо, вторая — будит.
    tool(&d, "plan_set", json!({ "steps": ["Две задачи #1 ● #2 ●"] })).await.unwrap();
    tool(&d, "plan_step", json!({ "id": 1, "status": "waiting" })).await.unwrap();
    autopilot::on_turn_end(&d, "mega", "жду", 1, 0, true);
    let n = events_sent(&e, &cur.id).len();
    d.board.update_task("mega", &a.id, |t| t.status = "done".into()).unwrap();
    session::curator_note(&d, "mega", &a.id, "влита и в Done", false).await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(events_sent(&e, &cur.id).len(), n, "{:?}", events_sent(&e, &cur.id));
    d.board.update_task("mega", &b.id, |t| t.status = "done".into()).unwrap();
    session::curator_note(&d, "mega", &b.id, "влита и в Done", false).await;
    assert!(wait_until(|| events_sent(&e, &cur.id).len() > n, 3000).await, "{:?}", e.fake.sent_to(&cur.id));
    assert!(events_sent(&e, &cur.id).last().unwrap().contains("все задачи готовы"));
}
