//! Уровень рассуждения: задачи (запуск, смена на границе фазы) и следующий ход куратора.

use serde_json::json;

use super::tests::{env_with, new_task, settle, task};
use super::{engine, mcp, session, Caller, Role};
use crate::claude_api::CreateSession;

fn curator() -> Caller {
    Caller { project: "mega".into(), role: Role::Curator, chat: None }
}

fn last_for(e: &super::tests::Env, key: &str) -> CreateSession {
    e.fake.created.lock().unwrap().iter().rev().find(|c| c.task_key.as_deref() == Some(key)).cloned().unwrap()
}

#[tokio::test]
async fn task_effort_reaches_session_and_phase_restarts_with_resume() {
    let e = env_with("merge", 3);
    // Свои id сессий: закрытые сессии помнятся глобально по id (`remember_closed`), а другие тесты
    // шлют в «s0»… — не должны попасть к этому куратору.
    *e.fake.prefix.lock().unwrap() = "eff".into();
    let d = &e.desk;
    let a = engine::create_task(d, "mega", engine::NewTask { effort: Some("low".into()), ..new_task("Своя") }).await.unwrap();
    let b = engine::create_task(d, "mega", new_task("Доски")).await.unwrap();
    let g = engine::create_task(d, "mega", engine::NewTask { effort: Some("max".into()), model: Some("grok-4.6".into()), ..new_task("Grok") }).await.unwrap();
    for id in [&a.id, &b.id, &g.id] {
        engine::move_task(d, "mega", id, "move_to_planning", true).await.unwrap();
    }
    let (ka, kb, kg) = (format!("board:{}", a.id), format!("board:{}", b.id), format!("board:{}", g.id));
    assert_eq!(last_for(&e, &ka).setup.effort.as_deref(), Some("low"));
    assert_eq!(last_for(&e, &kb).setup.effort.as_deref(), Some("high"), "без своего — board.effort");
    // Не Claude и вариантов нет: флаг не передаётся, запуск не падает, карточка пишет почему.
    assert_eq!(last_for(&e, &kg).setup.effort, None);
    assert_eq!(task(&e, &g.id).effort_note.as_deref(), Some("не применяется к grok-4.6"));
    assert_eq!(task(&e, &a.id).effort_note.as_deref(), Some("--effort=low"));
    // В списке куратора — модель и уровень.
    let list = mcp::call(d, &curator(), "list_tasks", &json!({})).await.unwrap();
    assert!(list.as_str().unwrap().contains(" opus·low — Своя"), "{list}");

    // Куратор меняет уровень на запуске фазы: свободная сессия перезапускается с тем же разговором.
    let n = e.fake.created.lock().unwrap().len();
    let sdk = task(&e, &a.id).sdk_session_id.clone();
    mcp::call(d, &curator(), "move_task", &json!({ "task_id": a.id, "action": "move_to_running", "effort": "xhigh" })).await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap().len(), n + 1);
    let c = last_for(&e, &ka);
    assert_eq!((c.setup.effort.as_deref(), c.resume.clone()), (Some("xhigh"), sdk));
    let got = mcp::call(d, &curator(), "get_task", &json!({ "task_id": a.id })).await.unwrap();
    assert_eq!((got["effort"].as_str(), got["effortNote"].as_str()), (Some("xhigh"), Some("--effort=xhigh")));
    // Тот же уровень — без перезапуска.
    mcp::call(d, &curator(), "move_task", &json!({ "task_id": b.id, "action": "move_to_running", "effort": "high" })).await.unwrap();
    assert_eq!(e.fake.created.lock().unwrap().len(), n + 1);
    // Неизвестный уровень — ошибка, а не тихий уровень доски.
    assert!(mcp::call(d, &curator(), "start_task", &json!({ "task_id": b.id, "effort": "turbo" })).await.is_err());
}

#[tokio::test]
async fn curator_next_effort_one_turn_then_board() {
    let e = env_with("merge", 3);
    // Свои id сессий: закрытые сессии помнятся глобально по id (`remember_closed`), а другие тесты
    // шлют в «s0»… — не должны попасть к этому куратору.
    *e.fake.prefix.lock().unwrap() = "eff".into();
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    let first = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!(first.setup.effort.as_deref(), Some("high"));
    mcp::call(d, &curator(), "next_effort", &json!({ "level": "low" })).await.unwrap();
    // Ход, в котором куратор позвал инструмент, кончился — перезапуск с `--resume` на low.
    e.fake.finish_turn(&s0.id, "ok");
    settle().await;
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(c.coordinator);
    assert_eq!((c.setup.effort.as_deref(), c.resume.as_deref()), (Some("low"), s0.sdk_session_id.as_deref()));
    assert_eq!(c.setup.append, first.setup.append, "тот же промпт — кэш не ломается");
    let s1 = d.board.get("mega").curator.session_id.clone().unwrap();
    assert_ne!(s1, s0.id);
    // Следующий ход прошёл на low — назад к уровню доски.
    e.fake.finish_turn(&s1, "ok");
    settle().await;
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!(c.setup.effort.as_deref(), Some("high"));
    assert!(c.resume.is_some());
    let cur = d.board.get("mega").curator.clone();
    assert_eq!((cur.effort, cur.launched_effort), (None, None));

    // sticky — держится после хода.
    let s2 = cur.session_id.unwrap();
    mcp::call(d, &curator(), "next_effort", &json!({ "level": "max", "sticky": true })).await.unwrap();
    e.fake.finish_turn(&s2, "ok");
    settle().await;
    let s3 = d.board.get("mega").curator.session_id.clone().unwrap();
    let n = e.fake.created.lock().unwrap().len();
    e.fake.finish_turn(&s3, "ok");
    settle().await;
    assert_eq!(e.fake.created.lock().unwrap().len(), n, "sticky: без перезапуска");
    assert_eq!(d.board.get("mega").curator.effort.as_deref(), Some("max"));
}

#[tokio::test]
async fn curator_restarts_after_turn_when_project_mcp_changed() {
    let e = env_with("merge", 3);
    *e.fake.prefix.lock().unwrap() = "mcpst".into();
    let d = &e.desk;
    let s0 = session::ensure_curator(d, "mega", None).await.unwrap();
    // Процесс запущен до изменения MCP проекта (владелец одобрил сервер сам — без перезапуска по карточке).
    for s in e.fake.sessions.lock().unwrap().iter_mut().filter(|s| s.id == s0.id) {
        s.created_at = "2026-01-01T00:00:00.000Z".into();
    }
    let n = e.fake.created.lock().unwrap().len();
    e.fake.finish_turn(&s0.id, "ok");
    settle().await;
    assert_eq!(e.fake.created.lock().unwrap().len(), n, "MCP не менялись — без перезапуска");
    let c: crate::project_mcp::Change = serde_json::from_value(json!({
        "id": "c1", "op": "add", "name": "demo", "def": { "command": "/bin/true" }, "by": "owner", "at": "2026-01-02T00:00:00.000Z"
    }))
    .unwrap();
    d.project_mcp.apply_change("mega", &c, None).unwrap();
    e.fake.finish_turn(&s0.id, "ok");
    settle().await;
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(c.coordinator);
    assert_eq!(c.resume.as_deref(), s0.sdk_session_id.as_deref(), "тот же разговор");
    assert_ne!(d.board.get("mega").curator.session_id.as_deref(), Some(s0.id.as_str()));
}
