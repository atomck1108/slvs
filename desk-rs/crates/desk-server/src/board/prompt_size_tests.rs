//! Замер промптов агентам (не тест поведения, `#[ignore]`): символы и оценка токенов по видам агентов.
//! Запуск: `cargo test -p desk-server --lib prompt_size -- --ignored --nocapture`.
//!
//! Оценка токенов без токенизатора: кириллица — 1 токен на 2,25 символа, остальное — байты / 4.

use std::sync::Arc;

use serde_json::{json, Value};

use super::memory::Agent;
use super::tests::{env_board, env_conf, new_task, Env};
use super::{autopilot, chat_plan, engine, mcp, session, Caller, Role};
use crate::Desk;

fn tokens(s: &str) -> usize {
    let cyr = s.chars().filter(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')).count();
    let rest: usize = s.chars().filter(|c| !matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')).map(char::len_utf8).sum();
    (cyr as f64 / 2.25 + rest as f64 / 4.0).round() as usize
}

fn row(kind: &str, s: &str) {
    let cyr = s.chars().filter(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')).count();
    println!("| {kind} | {} | {} | {} |", s.chars().count(), cyr, tokens(s));
}

async fn tools_list(d: &Arc<Desk>, role: Role, project: &str, chat: Option<&str>) -> String {
    let caller = Caller { project: project.into(), role, chat: chat.map(String::from) };
    let r = mcp::handle(d, &caller, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await.unwrap();
    serde_json::to_string(&r["result"]["tools"]).unwrap()
}

fn dump(name: &str, text: &str) {
    if let Ok(dir) = std::env::var("PROMPT_DUMP") {
        std::fs::create_dir_all(&dir).ok();
        std::fs::write(format!("{dir}/{name}.txt"), text).ok();
    }
}

fn redmine_env() -> (Env, tempfile::TempDir) {
    let repos = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for name in ["acme-api", "acme-web"] {
        let r = repos.path().join(name);
        std::fs::create_dir_all(&r).unwrap();
        assert!(desk_claude::command::std_command("git").current_dir(&r).args(["init", "-q", "-b", "main"]).status().unwrap().success());
        paths.push(r.to_string_lossy().into_owned());
    }
    (env_conf("ask", 3, json!({}), json!({}), json!({}), json!({ "redmineBoard": { "agtx": { "repos": paths } } })), repos)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn prompt_size_report() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false, "curator": { "autoContinueSeconds": 3600 } }));
    let d = &e.desk;
    println!("| вид | символов | кириллицы | ~токенов |\n|---|---|---|---|");

    // Знания проекта как у живого: `LIVE_BRIEF=…/projects/<проект>/brief.json` — уроки и заметки
    // (карта строится заново по тестовому репозиторию).
    if let Ok(src) = std::env::var("LIVE_BRIEF") {
        let dir = d.board.knowledge_dir("mega");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(src, dir.join("brief.json")).unwrap();
    }

    // Агент задачи: системный промпт и сообщения фаз — сильная модель (по умолчанию opus) и слабая.
    let mut a = None;
    for (tier, model) in [("сильная", None), ("подробная", Some("claude-sonnet-5-5"))] {
        let mut t = new_task("Починить зависание доски на сортировке");
        t.acceptance = "сортировка не вешает доску; тесты зелёные".into();
        t.model = model.map(String::from);
        let task = engine::create_task(d, "mega", t).await.unwrap();
        engine::move_task(d, "mega", &task.id, "move_to_planning", true).await.unwrap();
        let task_sys = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
        let sid = d.board.task("mega", &task.id).unwrap().session_id.unwrap();
        let task_msg = e.fake.sent_to(&sid)[0].clone();
        dump(&format!("task_system_{tier}"), &task_sys);
        dump(&format!("task_planning_{tier}"), &task_msg);
        row(&format!("агент задачи ({tier}): системный промпт"), &task_sys);
        row(&format!("агент задачи ({tier}): сообщение Planning"), &task_msg);
        for phase in ["running", "review"] {
            let p = if model.is_none() { &d.config().board.short_prompts } else { &d.config().board.prompts };
            row(&format!("агент задачи ({tier}): текст фазы {phase} (без заметок)"), p.for_phase(phase));
        }
        row(&format!("агент задачи ({tier}): всего"), &format!("{task_sys}{task_msg}"));
        a.get_or_insert(task);
    }
    let a = a.unwrap();

    // Куратор: системный промпт и первое пробуждение по плану (блок плана).
    let cur = session::ensure_curator(d, "mega", None).await.unwrap();
    let cur_sys = e.fake.created.lock().unwrap().last().unwrap().setup.append.clone();
    let caller = Caller { project: "mega".into(), role: Role::Curator, chat: None };
    mcp::call(d, &caller, "plan_set", &json!({ "steps": ["Починить зависание доски на сортировке", "Довести PR #350 до слияния", "Разобрать жалобу на ветки релиза"] })).await.unwrap();
    autopilot::owner_wrote(d, "mega");
    assert_eq!(autopilot::try_wake(d, "mega").await, Ok(true));
    let wake = e.fake.sent_to(&cur.id).last().cloned().unwrap();
    dump("curator_system", &cur_sys);
    dump("curator_wake", &wake);
    row("куратор: системный промпт", &cur_sys);
    row("куратор: первое пробуждение с планом", &wake);
    row("куратор: всего", &format!("{cur_sys}{wake}"));
    let _ = d.board.memory.get("mega", &Agent::Curator);

    // Обычный чат рабочего проекта.
    let mut setup = crate::app::session_setup(d, "mega").unwrap();
    chat_plan::apply(d, "mega", None, &mut setup);
    dump("work_chat_append", &setup.append);
    row("чат рабочего проекта: append", &setup.append);

    // Ревьюер.
    let task = d.board.task("mega", &a.id).unwrap();
    let review = super::quality::review_prompt(&task, "main", "diff --git a/a.txt b/a.txt\n+b\n", &[], crate::i18n::Lang::Ru);
    dump("reviewer", &review);
    row("ревьюер: промпт (без диффа)", &review);

    // Инструменты MCP доски.
    let cur_tools = tools_list(d, Role::Curator, "mega", None).await;
    let task_tools = tools_list(d, Role::Task(a.id.clone()), "mega", None).await;
    let chat_tools = tools_list(d, Role::Chat, "mega", Some("general")).await;
    let web_tools = serde_json::to_string(&crate::web_mcp::WebMcp::tools()).unwrap();
    dump("tools_curator", &cur_tools);
    dump("tools_task", &task_tools);
    dump("tools_chat", &chat_tools);
    row("MCP куратора: tools/list", &cur_tools);
    row("MCP агента задачи: tools/list", &task_tools);
    row("MCP чата (с планом): tools/list", &chat_tools);
    row("MCP web: tools/list", &web_tools);

    // Чат проекта с Redmine: append и инструменты.
    let (b, _repos) = redmine_env();
    let bd = &b.desk;
    let mut setup = crate::app::session_setup(bd, crate::projects::MAIN_PROJECT).unwrap();
    chat_plan::apply(bd, crate::projects::MAIN_PROJECT, Some("123"), &mut setup);
    dump("redmine_chat_append", &setup.append);
    row("чат проекта с Redmine: append", &setup.append);
    let bt = tools_list(bd, Role::Chat, crate::projects::MAIN_PROJECT, Some("123")).await;
    dump("tools_redmine_chat", &bt);
    row("MCP чата проекта с Redmine: tools/list", &bt);
    let _: Value = Value::Null;
}
