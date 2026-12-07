//! Модель по фазам: по умолчанию не меняется; по настройке — своя на каждой фазе; своя модель
//! задачи главнее; перезапуск через границу подписки; итоги моделей для маршрутизатора.

use serde_json::json;

use super::*;
use crate::board::store::{BoardFile, HistoryEntry, Task};
use crate::board::tests::{env_with, new_task, settle, sid, Env};
use crate::board::engine;
use crate::claude_api::ClaudeBackend;

fn settings(e: &Env, extra: Value) {
    let mut p = json!({ "id": "mega", "name": "Mega" });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(crate::project_store::store_file(dir), json!({ "projects": [p] }).to_string()).unwrap();
}

fn model(e: &Env, id: &str) -> Option<String> {
    e.fake.session(&sid(e, id)).and_then(|s| s.model)
}

#[tokio::test]
async fn default_keeps_one_model_for_all_phases() {
    let e = env_with("merge", 3);
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("одна модель")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let first = model(&e, &t.id);
    e.fake.finish_turn(&sid(&e, &t.id), "план");
    settle().await;
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    assert_eq!(model(&e, &t.id), first);
    assert!(!d.board.task("mega", &t.id).unwrap().history.iter().any(|h| h.kind == "model"));
}

#[tokio::test]
async fn phase_models_switch_in_same_session_and_respect_owner_choice() {
    let e = env_with("merge", 3);
    settings(&e, json!({ "phaseModels": { "planning": "opus", "running": "sonnet", "review": "auto" } }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("по фазам")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let s0 = sid(&e, &t.id);
    assert_eq!(model(&e, &t.id).as_deref(), Some("opus"));
    e.fake.finish_turn(&s0, "план");
    settle().await;
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    // Та же подписка — та же сессия (разговор не рвётся), модель сменена.
    assert_eq!(sid(&e, &t.id), s0);
    assert_eq!(model(&e, &t.id).as_deref(), Some("sonnet"));
    let h = d.board.task("mega", &t.id).unwrap().history;
    assert!(h.iter().any(|x| x.kind == "model" && x.text.contains("running: opus → sonnet")), "{h:?}");
    // Ревью — auto: модель не трогается.
    e.fake.finish_turn(&s0, "сделано");
    settle().await;
    engine::move_task(&d, "mega", &t.id, "move_to_review", true).await.unwrap();
    settle().await;
    assert_eq!(model(&e, &t.id).as_deref(), Some("sonnet"));
    // Своя модель задачи от владельца главнее фазы.
    let t2 = engine::create_task(&d, "mega", new_task("своя модель")).await.unwrap();
    d.task_models.set_task("mega", &t2.id, Some("haiku")).unwrap();
    assert_eq!(target(&d, "mega", &t2.id, "planning").await, None);
    assert_eq!(target(&d, "mega", &t.id, "planning").await.as_deref(), Some("opus"));
}

#[tokio::test]
async fn crossing_provider_restarts_with_new_conversation_and_handoff() {
    let e = env_with("merge", 3);
    settings(&e, json!({ "phaseModels": { "running": "cursor/gpt-5.2-codex" } }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("другой провайдер")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let s0 = sid(&e, &t.id);
    let sdk = d.board.task("mega", &t.id).unwrap().sdk_session_id;
    e.fake.finish_turn(&s0, "план");
    settle().await;
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let s1 = sid(&e, &t.id);
    assert_ne!(s1, s0, "новый процесс под другую подписку");
    assert_eq!(model(&e, &t.id).as_deref(), Some("cursor/gpt-5.2-codex"));
    let created = e.fake.created.lock().unwrap();
    // Другой провайдер (подписка Claude → Cursor): новый разговор, прежний — «Предыдущая часть».
    assert_eq!(created.last().unwrap().resume, None, "новый разговор, не --resume чужого");
    drop(created);
    let parts = d.board.memory.get("mega", &crate::board::memory::Agent::Task(t.id.clone())).parts;
    assert!(sdk.is_some_and(|s| parts.contains(&s)), "{parts:?}");
    // Сообщение фазы ушло в новую сессию.
    assert!(e.fake.sent_to(&s1).iter().any(|m| m.contains(&d.config().board.prompts.running)));
}

#[test]
fn stats_from_board_and_compact_json() {
    let h = |kind: &str, text: &str, at: &str| HistoryEntry { at: at.into(), kind: kind.into(), text: text.into() };
    let mut b = BoardFile::default();
    b.tasks.push(Task { id: "a".into(), status: "done".into(), launched_model: Some("opus".into()), review_rounds: 1, history: vec![h("phase", "planning", "2026-01-01T10:00:00Z"), h("note", "влита и в Done", "2026-01-01T11:00:00Z")], ..Task::default() });
    b.tasks.push(Task { id: "b".into(), status: "done".into(), launched_model: Some("opus".into()), history: vec![h("cancel", "отменена", "2026-01-01T10:00:00Z")], ..Task::default() });
    b.tasks.push(Task { id: "c".into(), status: "running".into(), launched_model: Some("sonnet".into()), review_rounds: 3, ..Task::default() });
    b.tasks.push(Task { id: "d".into(), status: "backlog".into(), ..Task::default() });
    let s = stats_from_board(&b);
    assert_eq!(s.len(), 2);
    let o = &s[0];
    assert_eq!((o.model.as_str(), o.tasks, o.finished, o.done, o.success_rate, o.avg_returns), ("opus", 2, 2, 1, Some(0.5), 0.5));
    assert_eq!(o.avg_minutes, Some(60.0));
    let j = stats_json(&s);
    assert_eq!(j[0], json!({ "m": "opus", "n": 2, "ok": 0.5, "ret": 0.5, "min": 60.0 }));
    assert_eq!(j[1], json!({ "m": "sonnet", "n": 1, "ret": 3.0 }));
    // В запросе маршрутизатора — сжато, в задаче.
    let mut rt = crate::model_router::RouterTask { title: "x".into(), ..Default::default() };
    rt.model_stats = j;
    let body = crate::model_router::build_request("r", &rt, &crate::model_router::RouterContext::default());
    let user = body["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("\"model_stats\"") && user.contains("\"ok\": 0.5"), "{user}");
    assert!(body["messages"][0]["content"].as_str().unwrap().contains("model_stats"));
}
