//! Продолжение после перезапуска: снимок при закрытии, агенты задач (этап, `maxParallel`, модель),
//! куратор по плану, чат посреди хода — один раз и на той же модели, что не продолжается, паузы.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;
use crate::board::engine;
use crate::board::memory::Step;
use crate::board::tests::{env_conf, new_task, settle, Env};

/// Панель с доской и `resume` из `extra` (паузы и готовность по умолчанию выключены).
fn env(max_parallel: u64, extra: Value) -> Env {
    let mut resume = json!({ "gapSeconds": 0, "readySeconds": 0 });
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        resume[k] = v;
    }
    env_conf("merge", max_parallel, json!({}), json!({}), json!({ "autoComplete": false }), json!({ "resume": resume }))
}

fn chat(id: &str, model: &str, in_turn: bool) -> SessionSnap {
    SessionSnap {
        session_id: id.into(),
        sdk_session_id: Some(format!("sdk-{id}")),
        project_id: "mega".into(),
        task_key: None,
        title: format!("Чат {id}"),
        kind: "chat".into(),
        model: Some(model.into()),
        launch_model: Some(model.into()),
        preferred_model: None,
        failover_reason: None,
        permission_mode: None,
        cwd: "/w".into(),
        in_turn,
        approvals: vec![],
        queued: None,
    }
}

fn snap(sessions: Vec<SessionSnap>, at: chrono::DateTime<Utc>) -> Snapshot {
    Snapshot { version: 1, at: at.to_rfc3339(), reason: "update".into(), commit: Some("aaaaaaaaaa".into()), sessions, tasks: vec![] }
}

/// Задача, агент которой работал, когда панель закрылась (как после `recover`).
async fn working_task(e: &Env, title: &str, model: &str) -> String {
    let t = engine::create_task(&e.desk, "mega", new_task(title)).await.unwrap();
    e.desk
        .board
        .update_task("mega", &t.id, |t| {
            t.status = "running".into();
            t.phase_status = Some("working".into());
            t.sdk_session_id = Some(format!("sdk-{}", t.id));
            t.launched_model = Some(model.into());
        })
        .unwrap();
    t.id
}

fn created_for(e: &Env, task: &str) -> Option<crate::claude_api::CreateSession> {
    e.fake.created.lock().unwrap().iter().find(|c| c.task_key.as_deref() == Some(format!("board:{task}").as_str())).cloned()
}

#[tokio::test]
async fn shutdown_snapshot_records_turns_queue_models_and_board() {
    let e = env(3, json!({}));
    let d = &e.desk;
    *e.fake.list_active.lock().unwrap() = true;
    let id = working_task(&e, "Шла", "cursor/gpt-5").await;
    let cur = crate::board::session::ensure_curator(d, "mega", Some("cursor/claude-4.5-sonnet".into())).await.unwrap();
    e.fake.set_status(&cur.id, SessionStatus::Running);
    on_shutdown(d, "update");
    assert!(d.restart.shutting_down());
    let s: Snapshot = serde_json::from_str(&std::fs::read_to_string(d.paths.data_dir.join(FILE)).unwrap()).unwrap();
    assert_eq!(s.reason, "update");
    let c = s.sessions.iter().find(|x| x.session_id == cur.id).unwrap();
    assert_eq!((c.kind.as_str(), c.in_turn, c.model.as_deref()), ("curator", true, Some("cursor/claude-4.5-sonnet")));
    let t = s.tasks.iter().find(|t| t.task_id == id).unwrap();
    assert_eq!((t.status.as_str(), t.phase_status.as_deref(), t.model.as_deref()), ("running", Some("working"), Some("cursor/gpt-5")));
    // Запись атомарная: временного файла не осталось; прочитанный снимок уходит в resume.last.json.
    let tmp_left = std::fs::read_dir(&d.paths.data_dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
    assert!(!tmp_left);
    assert!(take(&d.paths.data_dir).is_some());
    assert!(!d.paths.data_dir.join(FILE).exists() && d.paths.data_dir.join(LAST_FILE).exists());
}

#[tokio::test]
async fn restart_resumes_task_agents_on_same_model_and_respects_max_parallel() {
    let e = env(1, json!({}));
    let d = &e.desk;
    let a = working_task(&e, "Первая", "cursor/gpt-5").await;
    let b = working_task(&e, "Вторая", "opus").await;
    // Вторая была на запасной модели (переключение): она и остаётся.
    d.board.update_task("mega", &b.clone(), |t| {
        t.failover_model = Some("bothub/claude-opus-5.5".into());
        t.sdk_model = t.failover_model.clone();
    })
    .unwrap();
    let frozen = working_task(&e, "Замороженная", "opus").await;
    d.board.update_task("mega", &frozen, |t| t.frozen = true).unwrap();
    engine::recover(d);
    assert_eq!(d.board.task("mega", &a).unwrap().phase_status.as_deref(), Some("exited"));
    let r = run(d.clone(), None).await;
    settle().await;
    let ca = created_for(&e, &a).expect("агент первой поднят");
    assert_eq!(ca.resume.as_deref(), Some(format!("sdk-{a}").as_str()), "тот же разговор");
    assert_eq!(ca.model.as_deref(), Some("cursor/gpt-5"), "та же модель, не opus по умолчанию");
    let sent = e.fake.sent.lock().unwrap().clone();
    assert!(sent.iter().any(|(_, t)| t.contains("The panel restarted — continue stage Running")), "{sent:?}");
    assert!(e.fake.notices.lock().unwrap().iter().any(|(_, t)| t.contains("Продолжено после перезапуска")));
    // maxParallel = 1: вторая ждёт в очереди с той же фазой, замороженная не тронута.
    let tb = d.board.task("mega", &b).unwrap();
    assert_eq!((tb.pending_phase.as_deref(), tb.phase_status.as_deref()), (Some(engine::RESTART_PHASE), Some("queued")));
    assert!(created_for(&e, &frozen).is_none());
    assert_eq!((r.tasks, r.queued_tasks), (1, 1));
    // Первая закончила ход — очередь поднимает вторую на её запасной модели, с тем же сообщением.
    let sid = d.board.task("mega", &a).unwrap().session_id.unwrap();
    e.fake.finish_turn(&sid, "готово");
    for _ in 0..30 {
        settle().await;
        if created_for(&e, &b).is_some() {
            break;
        }
    }
    let cb = created_for(&e, &b).expect("вторая поднята из очереди");
    assert_eq!(cb.model.as_deref(), Some("bothub/claude-opus-5.5"));
    assert_eq!(cb.resume.as_deref(), Some(format!("sdk-{b}").as_str()));
}

#[tokio::test]
async fn review_restart_keeps_column_and_asks_for_verdict() {
    let e = env(3, json!({}));
    let d = &e.desk;
    let a = working_task(&e, "Ревью", "opus").await;
    d.board.update_task("mega", &a, |t| t.status = "review".into()).unwrap();
    engine::recover(d);
    run(d.clone(), None).await;
    assert_eq!(d.board.task("mega", &a).unwrap().status, "review", "колонка не меняется");
    let sent = e.fake.sent.lock().unwrap().clone();
    assert!(sent.iter().any(|(_, t)| t.contains("continue stage Review") && t.contains("ИТОГ")), "{sent:?}");
}

#[tokio::test]
async fn curator_with_open_plan_resumes_by_autopilot_on_its_last_model() {
    let e = env(3, json!({}));
    let d = &e.desk;
    d.last_models.record(None, "mega", "curator", Some("sonnet"), "owner");
    d.board.memory.update("mega", &Agent::Curator, |m| {
        m.plan.steps.push(Step { id: 1, text: "Довести PR до слияния".into(), status: "todo".into(), ..Default::default() });
        m.plan.next_id = 2;
    });
    let r = run(d.clone(), Some(snap(vec![], Utc::now()))).await;
    assert_eq!(r.curators, 1);
    let created = e.fake.created.lock().unwrap().clone();
    let c = created.iter().find(|c| c.coordinator).expect("куратор поднят");
    assert_eq!(c.model.as_deref(), Some("sonnet"), "последняя модель куратора, не opus");
    let sent = e.fake.sent.lock().unwrap().clone();
    assert!(sent.iter().any(|(_, t)| t.contains("Continue with the plan")), "{sent:?}");
    assert_eq!(r.summary().as_deref(), Some("Продолжено после обновления: куратор"));
}

#[tokio::test]
async fn paused_curator_and_empty_plan_are_not_resumed() {
    let e = env(3, json!({}));
    let d = &e.desk;
    assert!(plan(d, Some(&snap(vec![], Utc::now())), Utc::now()).is_empty(), "плана нет — куратор спит");
    d.board.memory.update("mega", &Agent::Curator, |m| {
        m.plan.steps.push(Step { id: 1, text: "Пункт".into(), status: "todo".into(), ..Default::default() });
        m.auto.paused = true;
    });
    assert!(plan(d, None, Utc::now()).is_empty(), "на паузе");
}

#[tokio::test]
async fn mid_turn_chat_continues_once_on_the_same_model_and_queue_is_delivered() {
    let e = env(3, json!({}));
    let d = &e.desk;
    let mut queued = chat("q", "cursor/gpt-5", false);
    queued.queued = Some(QueuedMessage { display_text: "и ещё".into(), with_context: false, prompt: "и ещё".into(), images: vec![], attachments: vec![] });
    let s = snap(vec![chat("a", "cursor/x-manual", true), chat("idle", "opus", false), queued], Utc::now());
    let r = run(d.clone(), Some(s)).await;
    assert_eq!(r.chats, 2);
    let created = e.fake.created.lock().unwrap().clone();
    let ca = created.iter().find(|c| c.resume.as_deref() == Some("sdk-a")).expect("чат посреди хода поднят");
    assert_eq!(ca.model.as_deref(), Some("cursor/x-manual"), "модель, выбранная вручную, сохранена");
    assert!(!created.iter().any(|c| c.resume.as_deref() == Some("sdk-idle")), "чат без хода не трогаем");
    let cq = created.iter().find(|c| c.resume.as_deref() == Some("sdk-q")).unwrap();
    assert_eq!(cq.model.as_deref(), Some("cursor/gpt-5"));
    // Выбор модели в панели показывает модель сессии.
    let sa = e.fake.sessions.lock().unwrap().iter().find(|x| x.id == "s0").cloned().unwrap();
    assert_eq!(sa.model.as_deref(), Some("cursor/x-manual"));
    let sent = e.fake.sent.lock().unwrap().clone();
    assert_eq!(sent.iter().filter(|(id, t)| *id == "s0" && t.contains("продолжай с того места")).count(), 1, "{sent:?}");
    assert!(sent.iter().any(|(id, t)| *id == "s1" && t == "и ещё"), "очередь владельца ушла: {sent:?}");
    let notices = e.fake.notices.lock().unwrap().clone();
    assert!(notices.iter().any(|(id, t)| id == "s0" && t.starts_with("Продолжено после перезапуска")), "{notices:?}");
}

#[tokio::test]
async fn approval_waiting_closed_and_stale_are_not_resumed() {
    let e = env(3, json!({ "maxAgeHours": 24 }));
    let d = &e.desk;
    let mut waiting = chat("w", "opus", true);
    waiting.approvals = vec!["git push".into()];
    let acts = plan(d, Some(&snap(vec![waiting.clone()], Utc::now())), Utc::now());
    assert_eq!(acts, vec![Action::Approval(waiting.clone())], "ждавший разрешения — только уведомление");
    let r = run(d.clone(), Some(snap(vec![waiting], Utc::now()))).await;
    assert_eq!((r.chats, r.approvals), (0, 1));
    assert!(e.fake.created.lock().unwrap().is_empty());
    // Снимок старше суток — ничего не продолжаем; задача, прерванная давно, — тоже.
    let old = Utc::now() - chrono::Duration::hours(30);
    assert!(plan(d, Some(&snap(vec![chat("a", "opus", true)], old)), Utc::now()).is_empty());
    let t = working_task(&e, "Давняя", "opus").await;
    engine::recover(d);
    d.board.update("mega", |b| b.tasks.iter_mut().for_each(|x| x.updated_at = old.to_rfc3339())).unwrap();
    assert!(plan(d, None, Utc::now()).is_empty(), "задача {t} прервана больше суток назад");
    // Выключено в конфиге — ничего.
    let e2 = env(3, json!({ "afterRestart": false }));
    working_task(&e2, "Шла", "opus").await;
    engine::recover(&e2.desk);
    assert_eq!(run(e2.desk.clone(), Some(snap(vec![chat("a", "opus", true)], Utc::now()))).await, Report::default());
    assert!(e2.fake.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn restarts_are_staggered() {
    let e = env(3, json!({ "gapSeconds": 1 }));
    let started = Instant::now();
    let r = run(e.desk.clone(), Some(snap(vec![chat("a", "opus", true), chat("b", "opus", true)], Utc::now()))).await;
    assert_eq!(r.chats, 2);
    assert!(started.elapsed() >= Duration::from_secs(1), "между продолжениями — пауза");
    let order: Vec<String> = e.fake.created.lock().unwrap().iter().filter_map(|c| c.resume.clone()).collect();
    assert_eq!(order, vec!["sdk-a", "sdk-b"]);
}

#[test]
fn update_script_writes_snapshot_before_graceful_kill() {
    let script = include_str!("../../../scripts/install-linux.sh");
    let prepare = script.find("/api/update/prepare-restart").expect("скрипт просит снимок");
    let term = script.find("pkill -TERM").expect("SIGTERM, а не сразу KILL");
    let kill = script.find("pkill -KILL").expect("KILL — только если не закрылась");
    assert!(prepare < term && term < kill);
    assert!(script.contains("seq 1 20"), "ждёт до 10 с");
}

#[test]
fn config_and_summary() {
    let c = ResumeConfig::from_config(&json!({ "maxAgeHours": 2, "gapSeconds": 9, "afterRestart": false }));
    assert_eq!((c.max_age_secs, c.gap_secs, c.after_restart), (7200, 9, false));
    assert_eq!(ResumeConfig::from_config(&Value::Null), ResumeConfig::default());
    let r = Report { curators: 1, tasks: 2, queued_tasks: 1, chats: 1, approvals: 0 };
    assert_eq!(r.summary().as_deref(), Some("Продолжено после обновления: куратор, 3 задачи, 1 чат"));
}
