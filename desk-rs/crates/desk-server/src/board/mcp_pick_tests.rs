use super::*;
use serde_json::json;

fn srv(name: &str, group: Group, file: &str) -> Server {
    let kind = if group == Group::Web { "web" } else { kind_of(name) };
    Server { name: name.into(), group, kind, file: file.into() }
}

fn catalog_fixture(dir: &Path) -> Vec<Server> {
    let prod = dir.join("acme-prod.json");
    std::fs::write(&prod, json!({ "mcpServers": { "clickhouse": { "command": "ch" }, "postgres": { "command": "pg" }, "grafana": { "url": "http://g" } } }).to_string()).unwrap();
    let proj = dir.join("p.run.json");
    std::fs::write(&proj, json!({ "mcpServers": { "sentry": { "command": "s" }, "redmine": { "command": "r" } } }).to_string()).unwrap();
    let web = dir.join("web.json");
    std::fs::write(&web, json!({ "mcpServers": { "web": { "type": "http", "url": "http://127.0.0.1/mcp/web" } } }).to_string()).unwrap();
    let (p, j, w) = (prod.to_string_lossy().into_owned(), proj.to_string_lossy().into_owned(), web.to_string_lossy().into_owned());
    vec![
        srv("clickhouse", Group::Prod, &p),
        srv("postgres", Group::Prod, &p),
        srv("grafana", Group::Prod, &p),
        srv("sentry", Group::Project, &j),
        srv("redmine", Group::Project, &j),
        srv("web", Group::Web, &w),
    ]
}

#[test]
fn auto_pick_across_sample_tasks() {
    let d = tempfile::tempdir().unwrap();
    let c = catalog_fixture(d.path());
    let p = |text: &str| pick(text, &c, &[], &[], false);
    // Вёрстка — ничего, кроме доски.
    assert!(p("Поправить отступы кнопки «Сохранить» в настройках").is_empty());
    // SQL и базы — ClickHouse и Postgres.
    assert_eq!(p("Посчитать в БД, сколько пользователей платили в мае (SQL)"), vec!["clickhouse", "postgres"]);
    assert_eq!(p("Медленный запрос к таблице orders в Postgres"), vec!["clickhouse", "postgres"]);
    assert_eq!(p("Выгрузить события из ClickHouse"), vec!["clickhouse"]);
    // Grafana и метрики.
    assert_eq!(p("Почему на дашборде Grafana провал метрик ночью"), vec!["grafana"]);
    // Поиск в интернете.
    assert_eq!(p("Изучи документацию vite 8 и найди в интернете, как включить rolldown"), vec!["web"]);
    // Сервер проекта по имени.
    assert_eq!(p("Разобрать ошибки из Sentry за неделю"), vec!["sentry"]);
    // «бд» — начало слова, а не кусок другого («бдительно» не база).
    assert!(p("Бдительно проверить вёрстку").is_empty());
    assert!(p("Сделать форму входа").is_empty());
}

#[test]
fn explicit_all_always_and_redmine() {
    let d = tempfile::tempdir().unwrap();
    let c = catalog_fixture(d.path());
    // Явный список — только он (без «авто»).
    assert_eq!(pick("SQL и Grafana", &c, &["web".into()], &[], false), vec!["web"]);
    // Список с auto — и то и другое.
    assert_eq!(pick("дашборд Grafana", &c, &["auto".into(), "sentry".into()], &[], false), vec!["grafana", "sentry"]);
    assert_eq!(pick("", &c, &["all".into()], &[], false).len(), c.len());
    // «Всегда» и Redmine у проектов с Redmine.
    assert_eq!(pick("вёрстка", &c, &[], &["grafana".into()], true), vec!["grafana", "redmine"]);
    assert_eq!(pick("вёрстка", &c, &[], &[], false), Vec::<String>::new());
}

fn setup_with(c: &[Server]) -> crate::claude_api::SessionSetup {
    let mut files: Vec<String> = c.iter().map(|s| s.file.clone()).collect();
    files.dedup();
    files.push("/d/board-mcp/p-t1.json".into());
    let mut s: crate::claude_api::SessionSetup =
        serde_json::from_value(json!({ "cwd": "/w", "additionalDirectories": [], "append": "", "agtxDir": null, "allowedTools": [], "disallowedTools": [] })).unwrap();
    s.mcp_configs = files;
    s.allowed_tools = vec!["mcp__clickhouse__run_select_query".into(), "mcp__grafana__search_dashboards".into(), "mcp__web__web_search".into(), "mcp__slvs".into(), "Bash(git add *)".into()];
    s.append = "Строка задачи\nMCP-серверы прода: clickhouse (ClickHouse). Это прод\nMCP проекта: sentry, redmine (инструменты…)\nПоиск в интернете: mcp__web__web_search (запрос)".into();
    s
}

#[test]
fn restrict_filters_files_tools_and_prompt() {
    let d = tempfile::tempdir().unwrap();
    let c = catalog_fixture(d.path());
    let out = d.path().join("out");
    let mut s = setup_with(&c);
    let dropped = restrict(&mut s, &c, &["clickhouse".into(), "redmine".into()], &out, "p-t1");
    assert_eq!(dropped, vec!["postgres", "grafana", "sentry", "web"]);
    // Файл прода и проекта — урезанные копии, web — убран, доска — на месте.
    assert_eq!(s.mcp_configs.len(), 3, "{:?}", s.mcp_configs);
    assert!(s.mcp_configs.contains(&"/d/board-mcp/p-t1.json".to_string()));
    let prod: Value = serde_json::from_str(&std::fs::read_to_string(out.join("p-t1-acme-prod.json")).unwrap()).unwrap();
    assert_eq!(prod["mcpServers"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["clickhouse"]);
    let proj: Value = serde_json::from_str(&std::fs::read_to_string(out.join("p-t1-p.run.json")).unwrap()).unwrap();
    assert_eq!(proj["mcpServers"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["redmine"]);
    assert!(!s.mcp_configs.iter().any(|f| f.ends_with("web.json")));
    // Исходные файлы не тронуты (их делят все сессии проекта).
    let orig: Value = serde_json::from_str(&std::fs::read_to_string(&c[0].file).unwrap()).unwrap();
    assert_eq!(orig["mcpServers"].as_object().unwrap().len(), 3);
    assert_eq!(s.allowed_tools, vec!["mcp__clickhouse__run_select_query", "mcp__slvs", "Bash(git add *)"]);
    assert!(!s.append.contains("Поиск в интернете") && s.append.contains("MCP-серверы прода") && s.append.contains("Строка задачи"));
    // Всё выбрано — настройка не меняется.
    let mut s2 = setup_with(&c);
    let before = s2.clone();
    let all: Vec<String> = c.iter().map(|x| x.name.clone()).collect();
    assert!(restrict(&mut s2, &c, &all, &out, "p-t1").is_empty());
    assert_eq!(s2, before);
}

#[test]
fn token_estimate() {
    assert_eq!(estimate_tools(&[]), 0);
    let one = json!({ "name": "a", "description": "x".repeat(400), "inputSchema": { "type": "object" } });
    let n = estimate_tools(std::slice::from_ref(&one));
    // ~4 байта на токен плюс обёртка.
    let bytes = serde_json::to_string(&one).unwrap().len() as u32;
    assert_eq!(n, bytes.div_ceil(4) + 8);
    assert!((100..140).contains(&n), "{n}");
    assert_eq!(estimate_tools(&[one.clone(), one]), n * 2);
    // Свои серверы считаются по описаниям: web — два инструмента, сотни токенов; доска — больше.
    let web = estimate_tools(&crate::web_mcp::WebMcp::tools());
    assert!((150..1500).contains(&web), "{web}");
    assert!(board_tokens(true) > board_tokens(false));
    assert!(board_tokens(false) > web);
}

#[test]
fn record_keeps_measured_tokens() {
    let d = tempfile::tempdir().unwrap();
    let r = |name: &str, ok: bool, tokens: Option<u32>| crate::prod_mcp::probe::ProbeResult {
        name: name.into(),
        transport: "stdio".into(),
        ok,
        ms: 1,
        server: None,
        tools: Some(3),
        error: None,
        stderr: None,
        tool_names: vec![],
        tool_tokens: tokens,
    };
    record(d.path(), "p", &[r("ch", true, Some(1200)), r("bad", false, None)]);
    let book = load_book(d.path());
    assert_eq!(book["p"]["ch"].tokens, 1200);
    assert!(!book["p"].contains_key("bad"));
    record(d.path(), "p", &[r("ch", true, Some(900))]);
    assert_eq!(load_book(d.path())["p"]["ch"].tokens, 900);
}

// ---------- сессия задачи: выбор, стабильность, request_mcp ----------

use super::super::tests::{env_with, settle, Env};

fn per_task(e: &Env, extra: Value) {
    let mut p = json!({ "id": "mega", "name": "Mega", "mcpPerTask": "auto" });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    crate::project_store::save_store(&e.desk.paths.data_dir, &json!({ "projects": [p] })).unwrap();
}

fn last_setup(e: &Env) -> crate::claude_api::SessionSetup {
    e.fake.created.lock().unwrap().last().unwrap().setup.clone()
}

fn has_web(s: &crate::claude_api::SessionSetup) -> bool {
    s.mcp_configs.iter().any(|f| f.ends_with("mcp/web.json"))
}

async fn launch(e: &Env, id: &str) -> crate::claude_api::SessionState {
    let ctx = super::super::engine::ctx(&e.desk, "mega").unwrap();
    super::super::engine::ensure_task_session(&e.desk, &ctx, id).await.unwrap()
}

#[tokio::test]
async fn existing_projects_keep_all_servers() {
    let e = env_with("merge", 5);
    let t = super::super::engine::create_task(&e.desk, "mega", super::super::tests::new_task("Кнопка")).await.unwrap();
    launch(&e, &t.id).await;
    let s = last_setup(&e);
    assert!(has_web(&s), "без mcpPerTask — все серверы, как раньше: {:?}", s.mcp_configs);
    assert!(!s.append.contains("MCP этой задачи"));
    assert_eq!(e.desk.board.task("mega", &t.id).unwrap().mcp_set, None);
}

#[tokio::test]
async fn auto_set_is_stable_across_turns_and_request_mcp_restarts() {
    let e = env_with("merge", 5);
    per_task(&e, json!({}));
    let d = &e.desk;
    let t = super::super::engine::create_task(d, "mega", super::super::tests::new_task("Поправить отступы кнопки")).await.unwrap();
    let s1 = launch(&e, &t.id).await;
    let setup = last_setup(&e);
    assert!(!has_web(&setup), "вёрстке web не нужен: {:?}", setup.mcp_configs);
    assert!(setup.mcp_configs.iter().any(|f| f.contains("board-mcp")), "доска всегда");
    assert!(!setup.allowed_tools.iter().any(|t| t.starts_with("mcp__web__")));
    assert!(setup.append.contains("MCP этой задачи: slvs") && setup.append.contains("request_mcp"));
    assert!(!setup.append.contains("Поиск в интернете: mcp__web__"));
    assert_eq!(d.board.task("mega", &t.id).unwrap().mcp_set, Some(vec![]));

    // Описание поменялось (теперь про интернет), сессия поднята заново с --resume: набор тот же.
    d.board.update_task("mega", &t.id, |x| x.description = "найди в интернете документацию".into()).unwrap();
    e.fake.set_status(&s1.id, crate::claude_api::SessionStatus::Closed);
    let _s2 = launch(&e, &t.id).await;
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(c.resume.is_some(), "продолжение разговора");
    assert!(!has_web(&c.setup), "набор не меняется до конца сессии (кэш промпта)");
    assert_eq!(c.setup.mcp_configs, setup.mcp_configs);

    // Агент просит web → заметка куратору; куратор даёт → перезапуск между ходами с --resume и web.
    let agent = Caller { project: "mega".into(), role: Role::Task(t.id.clone()), chat: None };
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    assert!(super::super::mcp::call(d, &agent, "request_mcp", &json!({ "name": "nope", "why": "x" })).await.is_err());
    let r = super::super::mcp::call(d, &agent, "request_mcp", &json!({ "name": "web", "why": "нужна документация vite" })).await.unwrap();
    assert_eq!(r["ok"], true);
    let inbox = d.board.get("mega").curator.inbox.clone();
    assert!(inbox.iter().any(|n| n.text.contains("grant_mcp") && n.text.contains("web")), "{inbox:?}");
    let created_before = e.fake.created.lock().unwrap().len();
    let g = super::super::mcp::call(d, &curator, "grant_mcp", &json!({ "task_id": t.id, "name": "web" })).await.unwrap();
    assert_eq!(g["granted"], true);
    for _ in 0..50 {
        if e.fake.created.lock().unwrap().len() > created_before {
            break;
        }
        settle().await;
    }
    let c = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert!(c.resume.is_some() && has_web(&c.setup), "{:?}", c.setup.mcp_configs);
    assert!(c.setup.allowed_tools.iter().any(|t| t == "mcp__web__web_search"));
    let task = d.board.task("mega", &t.id).unwrap();
    assert_eq!(task.mcp_granted, vec!["web"]);
    assert_eq!(task.mcp_set, Some(vec!["web".to_string()]));
    settle().await;
    assert!(e.fake.sent.lock().unwrap().iter().any(|(_, m)| m.contains("[MCP]") && m.contains("web")), "агенту — сообщение о новом сервере");
    // Уже подключён — запрос не идёт куратору.
    let again = super::super::mcp::call(d, &agent, "request_mcp", &json!({ "name": "web", "why": "x" })).await.unwrap();
    assert!(again["note"].as_str().unwrap().contains("уже подключён"));
}

#[tokio::test]
async fn curator_mcp_field_and_always_flag() {
    let e = env_with("merge", 5);
    per_task(&e, json!({}));
    let curator = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    let r = super::super::mcp::call(&e.desk, &curator, "create_task", &json!({ "title": "Вёрстка", "mcp": ["web"], "start": "planning" })).await.unwrap();
    let id = r["id"].as_str().unwrap();
    assert_eq!(e.desk.board.task("mega", id).unwrap().mcp, vec!["web"]);
    assert!(has_web(&last_setup(&e)), "куратор попросил web");
    // «Всегда» — каждой задаче.
    per_task(&e, json!({ "mcpAlways": ["web"] }));
    let t = super::super::engine::create_task(&e.desk, "mega", super::super::tests::new_task("Ещё вёрстка")).await.unwrap();
    launch(&e, &t.id).await;
    assert!(has_web(&last_setup(&e)));
}
