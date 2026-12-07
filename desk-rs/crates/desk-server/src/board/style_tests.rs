//! Стиль общения с владельцем (`style.rs`): попадает в системный промпт куратора и агента задачи,
//! пустой — промпт как раньше.

use serde_json::{json, Value};
use tower::ServiceExt;

use super::tests::{env_board, new_task, settle, Env};
use super::{engine, prompts, session, style};

const LINE: &str = "Communication style with the owner";

/// Доска `mega` с записью проекта в `projects.json` (`project` — его `communicationStyle`, `global` — общий).
fn env_style(project: Value, global: Value) -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 3600 } }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let mut p = json!({ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo } });
    if !project.is_null() {
        p[style::LIVE_KEY] = project;
    }
    let mut store = json!({ "version": 1, "projects": [p] });
    if !global.is_null() {
        store[style::LIVE_KEY] = global;
    }
    std::fs::write(dir.join("projects.json"), store.to_string()).unwrap();
    e
}

#[tokio::test]
async fn prompt_builders_add_style_only_when_set() {
    let e = env_style(Value::Null, Value::Null);
    let ctx = engine::ctx(&e.desk, "mega").unwrap();
    let t = engine::create_task(&e.desk, "mega", new_task("стиль")).await.unwrap();

    let cur = prompts::curator_prompt(&ctx, "инструкции", "");
    assert!(!cur.contains(LINE));
    assert_eq!(prompts::curator_prompt(&ctx, "инструкции", "  \n"), cur, "пустой стиль промпт не меняет");
    let styled = prompts::curator_prompt(&ctx, "инструкции", "кратко и по делу, без воды");
    assert_eq!(styled, format!("{cur}{}", style::prompt_line("кратко и по делу, без воды")), "стиль — отдельный абзац в конце");
    assert!(styled.contains("кратко и по делу, без воды"));

    let task = prompts::task_prompt(&ctx, &t, "main", "", "");
    assert!(!task.contains(LINE));
    assert_eq!(prompts::task_prompt(&ctx, &t, "main", "", " "), task);
    let styled = prompts::task_prompt(&ctx, &t, "main", "", "на ты");
    assert!(styled.starts_with(&task) && styled.contains(LINE) && styled.contains("на ты"), "{styled}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_get_style_from_project_settings() {
    let e = env_style(json!({ "curator": "кратко и по делу", "agents": "подробно, с причинами" }), json!({ "curator": "на ты" }));
    let d = &e.desk;
    let a = engine::create_task(d, "mega", new_task("агент со стилем")).await.unwrap();
    engine::move_task(d, "mega", &a.id, "move_to_planning", true).await.unwrap();
    settle().await;
    let task_sys = e.fake.created.lock().unwrap()[0].setup.append.clone();
    assert!(task_sys.contains("подробно, с причинами") && !task_sys.contains("кратко и по делу"), "{task_sys}");

    session::ensure_curator(d, "mega", None).await.unwrap();
    let cur_sys = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    assert!(cur_sys.contains("Communication style with the owner (set by the owner; applies to replies, reports and questions the owner reads): кратко и по делу"), "{cur_sys}");
    assert!(!cur_sys.contains("на ты"), "стиль проекта важнее общего");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn companion_moves_style_to_avatar_voice() {
    let e = env_style(json!({ "curator": "игриво, с шутками" }), Value::Null);
    let d = &e.desk;
    let dd = &d.paths.data_dir;
    crate::companion::save(dd, &crate::companion::Settings { enabled: true, ..Default::default() }).unwrap();
    let model = crate::companion::wardrobe::outfit_path(dd, "x");
    std::fs::create_dir_all(model.parent().unwrap()).unwrap();
    let mut glb = b"glTF".to_vec();
    glb.extend(2u32.to_le_bytes());
    glb.extend(64u32.to_le_bytes());
    glb.resize(64, 0);
    std::fs::write(model, glb).unwrap();
    session::ensure_curator(d, "mega", None).await.unwrap();
    let sys = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    assert!(!sys.contains(LINE), "с компаньоном чат деловой: {sys}");
    assert!(sys.contains("Avatar voice style (set by the owner; applies only to [say: …] lines, not to the chat text): игриво, с шутками"), "{sys}");
}

#[tokio::test]
async fn global_style_route_saves_and_shows() {
    let e = env_style(json!({ "agents": "подробно" }), Value::Null);
    let app = crate::project_store::routes().with_state(e.desk.clone());
    let body = json!({ "curator": " на ты ", "agents": "" }).to_string();
    let req = axum::http::Request::post("/api/settings/style").header("content-type", "application/json").body(axum::body::Body::from(body)).unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let v: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(v["communicationStyle"], json!({ "curator": "на ты" }));
    assert_eq!(v["projects"][0][style::LIVE_KEY], json!({ "agents": "подробно" }));
    assert_eq!(style::get(&e.desk, "mega"), ("на ты".into(), "подробно".into()));
    assert_eq!(style::get(&e.desk, "nope"), ("на ты".into(), "на ты".into()), "проект без записи — общий стиль");
}
