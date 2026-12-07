//! Пункт плана, ждущий внешний запуск CI: разбор `ci_run`, сохранение в плане, итог заметкой
//! куратору один раз, запасная проверка молчит, пока запуск идёт.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::github::RunView;
use crate::Desk;

use super::memory::{Agent, CiRun, MemoryStore, Step};
use super::tests::{env_board, Env};
use super::{autopilot, ci_watch, mcp, session, Caller, Role};

async fn tool(d: &Arc<Desk>, name: &str, args: Value) -> anyhow::Result<Value> {
    mcp::call(d, &Caller { project: "mega".into(), role: Role::Curator, chat: None }, name, &args).await
}

fn env() -> Env {
    let e = env_board("merge", 3, json!({}), json!({ "github": "acme/app" }), json!({ "curator": { "autoContinueSeconds": 3600 } }));
    let p = json!({ "id": "mega", "name": "Mega", "curatorWake": { "debounceSeconds": 1, "fallbackMinutes": 0 } });
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(crate::project_store::store_file(dir), json!({ "projects": [p] }).to_string()).unwrap();
    e
}

fn step(d: &Desk, id: u32) -> Step {
    d.board.memory.get("mega", &Agent::Curator).plan.steps.into_iter().find(|s| s.id == id).unwrap()
}

#[test]
fn ci_run_accepts_url_slug_and_id() {
    let r = CiRun::parse("https://github.com/acme/app/actions/runs/42/job/7?pr=1", None).unwrap();
    assert_eq!((r.repo.as_str(), r.id, r.url.as_str()), ("acme/app", 42, "https://github.com/acme/app/actions/runs/42"));
    assert_eq!(CiRun::parse("acme/app#43", None).unwrap().id, 43);
    assert_eq!(CiRun::parse("44", Some("acme/app")).unwrap().repo, "acme/app");
    assert!(CiRun::parse("44", None).is_err());
    assert!(CiRun::parse("acme#45", None).is_err());
    assert!(CiRun::parse("https://github.com/acme/app/pull/3", None).is_err());
}

/// `ci_run` ставит пункт в ожидание запуска; ожидание лежит в плане на диске; уход из ожидания
/// снимает слежку; старый план без поля читается.
#[tokio::test]
async fn ci_wait_is_stored_with_the_plan() {
    let e = env();
    let d = e.desk.clone();
    tool(&d, "plan_set", json!({ "steps": ["Выпустить релиз через CI сборку", "Разобрать жалобы на релиз"] })).await.unwrap();
    tool(&d, "plan_update", json!({ "id": 1, "ci_run": "https://github.com/acme/app/actions/runs/123", "note": "ждём сборку" })).await.unwrap();
    let s = step(&d, 1);
    assert!(s.waits_ci() && s.waiting_for.as_deref() == Some("ci"), "{s:?}");
    assert!(d.board.memory.get("mega", &Agent::Curator).plan.block(&Agent::Curator).contains("CI run acme/app#123"));
    // Перезапуск панели: план читается с диска.
    let fresh = MemoryStore::new(&d.paths.data_dir.join("projects"));
    assert_eq!(fresh.get("mega", &Agent::Curator).plan.steps[0].ci.as_ref().map(|c| c.id), Some(123));
    // Номер запуска — репозиторий проекта.
    tool(&d, "plan_step", json!({ "id": 2, "status": "waiting", "ci_run": 7 })).await.unwrap();
    assert_eq!(step(&d, 2).ci.map(|c| c.repo), Some("acme/app".into()));
    assert!(tool(&d, "plan_step", json!({ "id": 2, "status": "doing", "ci_run": 8 })).await.is_err());
    tool(&d, "plan_step", json!({ "id": 2, "status": "doing" })).await.unwrap();
    let s = step(&d, 2);
    assert!(s.ci.is_none() && s.waiting_for.is_none(), "{s:?}");
    // Старый пункт без поля.
    let old: Step = serde_json::from_str(r#"{"id":1,"text":"x","status":"waiting","waitingFor":"owner"}"#).unwrap();
    assert!(old.ci.is_none() && !old.waits_ci());
}

/// Запуск идёт — запасная проверка молчит; завершился — итог в пункт, одна заметка [доска]
/// куратору, и пункт снова считается застоем, если куратор его не тронул.
#[tokio::test]
async fn finished_run_notes_curator_once_and_fallback_resumes() {
    let e = env();
    let d = e.desk.clone();
    let cur = session::ensure_curator(&d, "mega", None).await.unwrap();
    tool(&d, "plan_set", json!({ "steps": ["Выпустить релиз через CI сборку", "Узнать у владельца про домен"] })).await.unwrap();
    tool(&d, "plan_step", json!({ "id": 1, "status": "waiting", "ci_run": "acme/app#123" })).await.unwrap();
    tool(&d, "plan_update", json!({ "id": 2, "status": "waiting", "waiting_for": "owner", "question": "Какой домен?" })).await.unwrap();
    autopilot::on_turn_end(&d, "mega", "жду сборку", 1, 0, true);
    assert_eq!(autopilot::stall_reason(&d, "mega"), None);
    assert_eq!(ci_watch::watched(&d, "mega").len(), 1);

    let n = e.fake.sent_to(&cur.id).len();
    let v = RunView { status: "completed".into(), conclusion: "failure".into(), name: "release".into(), url: "https://github.com/acme/app/actions/runs/123".into(), ..Default::default() };
    assert!(ci_watch::finish(&d, "mega", 1, 123, &v, None).await);
    assert!(!ci_watch::finish(&d, "mega", 1, 123, &v, None).await, "итог уже записан");
    assert_eq!(step(&d, 1).ci.and_then(|c| c.conclusion), Some("failure".into()));
    assert!(ci_watch::watched(&d, "mega").is_empty());
    // Заметка проходит окно сбора событий (1 с).
    for _ in 0..60 {
        if e.fake.sent_to(&cur.id).len() > n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent = e.fake.sent_to(&cur.id)[n..].to_vec();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("[доска] CI release #123: failure, https://github.com/acme/app/actions/runs/123"), "{}", sent[0]);
    // Запуск кончился, куратор пункт не тронул — запасная проверка снова видит застой.
    assert!(autopilot::stall_reason(&d, "mega").is_some_and(|r| r.contains("ни один агент")));
}
