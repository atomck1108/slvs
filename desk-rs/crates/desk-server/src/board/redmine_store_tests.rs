//! Проект с Redmine, перенесённый в хранилище настроек (`projects.json`) из старого конфига: репозитории —
//! только в `redmineBoard.agtx.repos` и `projectHints`, Redmine — ключами верхнего уровня. Задачи владельца,
//! куратора, чата задачи Redmine и «На доску» попадают на его свою доску и после переноса,
//! и после правок на странице настроек (выключенная доска agtx, пустые `repos`).

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use super::tests::Fake;
use crate::config::{self, Paths};
use crate::projects::MAIN_PROJECT;

pub(crate) struct StoreEnv {
    pub(crate) _tmp: tempfile::TempDir,
    pub(crate) paths: Paths,
    pub(crate) desk: Arc<crate::Desk>,
}

fn git_init(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for args in [&["init", "-q", "-b", "main"][..], &["commit", "-q", "--allow-empty", "-m", "init"][..]] {
        let st = desk_claude::command::std_command("git")
            .current_dir(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(st.success());
    }
}

/// Конфиг из файла с проектом с Redmine: репозитории — в `redmineBoard.agtx` и подсказках, без `repos`.
pub(crate) fn old_redmine_config(redmine_url: &str) -> Value {
    json!({
        "router": { "enabled": false },
        "board": { "engine": "native", "maxParallel": 3, "autoComplete": false },
        "redmineUrl": redmine_url,
        "redmineApiKey": "k-secret-redmine-key",
        "reposRoot": "~/CodeProjects",
        "vaultPath": "~/vault",
        "git": "ask",
        (crate::ext::BOARD_KEY): { "agtx": { "repos": ["acme-api", "acme-web"], "tui": "all", "redmineComments": true } },
        "projectHints": { "vectors": { "Billing": ["acme-web"], "API": ["acme-api"] }, "keywords": { "админк": ["acme-admin"] } },
        "projects": [{ "id": "mega", "name": "Mega", "repos": ["~/mega"], "agtx": true, "git": "merge" }]
    })
}

/// Панель со старым конфигом: первый `load_config` переносит его в хранилище. `edit` правит
/// хранилище после переноса (как страница настроек) — и панель стартует заново.
pub(crate) fn store_env(redmine_url: &str, edit: impl FnOnce(&mut Value)) -> StoreEnv {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    for r in ["CodeProjects/acme-api", "CodeProjects/acme-web", "CodeProjects/acme-admin", "mega"] {
        git_init(&home.join(r));
    }
    std::fs::create_dir_all(home.join("vault")).unwrap();
    std::fs::create_dir_all(home.join(".cli-proxy-api")).unwrap();
    std::fs::write(home.join(".cli-proxy-api/keys.env"), "CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL=http://127.0.0.1:9\n").unwrap();
    let root = home.join("harness/workspaCE");
    let data = home.join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(root.join("desk.config.json"), old_redmine_config(redmine_url).to_string()).unwrap();
    let paths = Paths { desk_root: root.clone(), data_dir: data.clone(), web_dist: root.join("web/dist") };
    let env = config::tests::fake_env(&home);
    // Первый старт: перенос.
    let first = config::load_config(&paths, &env).unwrap();
    assert!(first.from_store, "настройки перенесены в хранилище");
    let mut store = crate::project_store::read_store(&data).unwrap();
    edit(&mut store);
    crate::project_store::save_store(&data, &store).unwrap();
    // Второй старт — по хранилищу (с правками владельца).
    let cfg = config::load_config(&paths, &env).unwrap();
    assert!(cfg.from_store);
    let desk = crate::Desk::new(paths.clone(), cfg, Arc::new(env));
    let fake = Arc::new(Fake::default());
    desk.set_claude(fake);
    StoreEnv { _tmp: tmp, paths, desk }
}

pub(crate) async fn serve(d: &Arc<crate::Desk>) -> String {
    let app = crate::app::router(d.clone())
        .layer(axum::middleware::from_fn_with_state(d.clone(), crate::app::guard))
        .layer(axum::Extension(crate::app::Remote(false)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await.unwrap() });
    format!("http://localhost:{}", addr.port())
}

fn main_entry(store: &mut Value) -> &mut Value {
    store["projects"].as_array_mut().unwrap().iter_mut().find(|p| p["id"] == MAIN_PROJECT).unwrap()
}

/// Правки владельца на странице настроек до этой починки: выключил «Доску agtx по задачам Redmine»
/// (agtx давно не используется), список «Репозитории» пуст — его страница показывала «Нет».
fn agtx_board_switched_off(store: &mut Value) {
    let b = main_entry(store);
    b["redmineBoard"] = Value::Null;
    b.as_object_mut().unwrap().remove("redmineBoard");
    b["repos"] = json!([]);
}

fn names(d: &crate::Desk) -> Vec<String> {
    super::project_ctx(&d.config(), MAIN_PROJECT).map(|c| c.repos.iter().map(|(n, _)| n.clone()).collect()).unwrap_or_default()
}

#[test]
fn migrated_main_has_repos_and_native_board() {
    let e = store_env("http://127.0.0.1:9", |_| {});
    assert!(super::native(&e.desk.config(), MAIN_PROJECT), "у перенесённого Main своя доска");
    assert_eq!(names(&e.desk), vec!["acme-api", "acme-web"]);
    // Репозитории записаны в настройки проекта (их видно на странице), флагов agtx в записи нет.
    let store = crate::project_store::read_store(&e.paths.data_dir).unwrap();
    let b = store["projects"].as_array().unwrap().iter().find(|p| p["id"] == MAIN_PROJECT).unwrap().clone();
    let repos: Vec<&str> = b["repos"].as_array().unwrap().iter().filter_map(|r| r["name"].as_str()).collect();
    assert_eq!(repos, vec!["acme-api", "acme-web"], "{b}");
    assert!(b.get("redmineBoard").is_none(), "{b}");
    // Данные agtx не потеряны: в `legacyAgtx` (для однократного импорта задач agtx).
    assert_eq!(b["legacyAgtx"]["redmineBoard"]["agtx"]["repos"], json!(["acme-api", "acme-web"]), "{b}");
    let mega = store["projects"].as_array().unwrap().iter().find(|p| p["id"] == "mega").unwrap().clone();
    assert!(mega.get("agtx").is_none() && mega["legacyAgtx"]["agtx"] == json!(true), "{mega}");
    // Импорт задач прежней доски agtx по-прежнему знает её репозитории.
    assert_eq!(e.desk.config().redmine_board.repos.len(), 2);
    assert!(e.desk.config().project("mega").unwrap().agtx.is_some(), "папка agtx Mega — для импорта");
}

#[test]
fn store_without_agtx_board_is_repaired_on_start() {
    // Хранилище уже было сохранено без доски agtx и с пустыми `repos`: при старте они берутся из
    // старого конфига (`redmineBoard.agtx.repos`), а записанное владельцем не трогается.
    let e = store_env("http://127.0.0.1:9", agtx_board_switched_off);
    assert!(super::native(&e.desk.config(), MAIN_PROJECT), "Main снова со своей доской");
    assert_eq!(names(&e.desk), vec!["acme-api", "acme-web"]);

    let own = store_env("http://127.0.0.1:9", |s| {
        agtx_board_switched_off(s);
        main_entry(s)["repos"] = json!([{ "name": "admin", "path": "~/CodeProjects/acme-admin" }]);
    });
    assert_eq!(names(&own.desk), vec!["admin"], "репозитории владельца не перезаписаны");
}

/// Все пути заведения задачи на доску Main после переноса и правок владельца — на свою доску.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_curator_and_chat_tasks_land_on_migrated_main_board() {
    let e = store_env("http://127.0.0.1:9", agtx_board_switched_off);
    let d = e.desk.clone();
    let base = serve(&d).await;
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().unwrap();
    let post = |path: String, body: Value| {
        let (http, base) = (http.clone(), base.clone());
        async move { http.post(format!("{base}{path}")).header("origin", "http://localhost:5173").json(&body).send().await.unwrap() }
    };
    // Владелец: «+ задача», с бюджетом и критериями.
    let r = post(format!("/api/p/{MAIN_PROJECT}/board/tasks"), json!({ "title": "от владельца", "repo": "acme-web", "budget": 3, "acceptance": "готово" })).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    // Куратор.
    let cur = super::Caller { project: MAIN_PROJECT.into(), role: super::Role::Curator, chat: None };
    super::mcp::call(&d, &cur, "create_task", &json!({ "title": "от куратора", "repo": "acme-api", "size": "M", "budget": 2 })).await.unwrap();
    // Чат задачи Redmine: инструменты доски есть, задача — в Backlog.
    let setup = crate::app::session_setup(&d, MAIN_PROJECT).unwrap();
    assert!(setup.allowed_tools.iter().any(|t| t == "mcp__slvs__create_task"), "{:?}", setup.allowed_tools);
    let chat = super::Caller { project: MAIN_PROJECT.into(), role: super::Role::Chat, chat: None };
    super::mcp::call(&d, &chat, "create_task", &json!({ "title": "из чата Redmine", "repo": "acme-web" })).await.unwrap();

    let board: Value = http.get(format!("{base}/api/p/{MAIN_PROJECT}/board")).send().await.unwrap().json().await.unwrap();
    assert_eq!(board["engine"], "native", "{board}");
    let titles: Vec<&str> = board["tasks"].as_array().unwrap().iter().filter_map(|t| t["title"].as_str()).collect();
    assert_eq!(titles.len(), 3, "{board}");
    for t in ["от владельца", "от куратора", "из чата Redmine"] {
        assert!(titles.contains(&t), "нет «{t}»: {titles:?}");
    }
}
