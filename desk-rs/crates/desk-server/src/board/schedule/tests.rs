//! Планирование очереди: пересечения файлов, защита от голодания, пропуск Planning у маленьких
//! задач, предпланирование и его `touches`.

use std::time::Duration;

use serde_json::{json, Value};

use super::*;
use crate::board::store::Task;
use crate::board::tests::{env_board, new_task, settle, Env};
use crate::board::{engine, mcp};

/// Настройки проекта `mega` в хранилище (как их пишет страница настроек).
fn settings(e: &Env, extra: Value) {
    let mut p = json!({ "id": "mega", "name": "Mega" });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(crate::project_store::store_file(dir), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
}

fn env(max_parallel: u64, auto: bool) -> Env {
    env_board("merge", max_parallel, json!({}), json!({}), json!({ "autoComplete": auto, "autoMergeRetries": 1, "notifyDone": false }))
}

fn task(e: &Env, id: &str) -> Task {
    e.desk.board.task("mega", id).unwrap()
}

async fn wait_for(e: &Env, id: &str, ok: impl Fn(&Task) -> bool) -> Task {
    for _ in 0..100 {
        settle().await;
        let t = task(e, id);
        if ok(&t) {
            return t;
        }
    }
    let t = task(e, id);
    panic!("задача не дошла: {} {:?} {:?} {:?}\n{:#?}", t.status, t.phase_status, t.sched, t.blocked_reason, t.history.iter().rev().take(8).collect::<Vec<_>>());
}

/// Задача с путями из плана.
async fn with_touches(e: &Env, title: &str, touches: &[&str]) -> String {
    let t = engine::create_task(&e.desk, "mega", new_task(title)).await.unwrap();
    let list: Vec<String> = touches.iter().map(|s| s.to_string()).collect();
    e.desk.board.update_task("mega", &t.id, |t| t.sched.touches = list.clone()).unwrap();
    t.id
}

fn working(t: &Task) -> bool {
    t.phase_status.as_deref() == Some("working")
}

// ---------- чистые функции ----------

#[test]
fn config_defaults_and_parsing() {
    let d = SchedConfig::default();
    assert!(d.avoid_overlap && d.strictness == Strictness::File && d.max_wait == Duration::from_secs(7200));
    assert_eq!(d.skip_planning_for, vec!["S".to_string()]);
    assert!(!d.skip_explicit && d.skips("S", true) && !d.skips("S", false), "по умолчанию S без плана — только при проверках в воротах");
    assert_eq!(d.preplan_slots, 0, "в тестах предпланирование выключено");
    let c = SchedConfig::from_entry(&json!({ "scheduling": { "avoidOverlap": false, "overlapStrictness": "dir", "maxWaitMinutes": 5, "skipPlanningFor": ["s", "M"], "prePlanSlots": 2 } }));
    assert!(!c.avoid_overlap && c.strictness == Strictness::Dir && c.max_wait == Duration::from_secs(300) && c.preplan_slots == 2);
    assert!(c.skip_explicit && c.skips("S", false) && c.skips("M", false) && !c.skips("L", true));
    assert!(!SchedConfig::from_entry(&json!({ "scheduling": { "skipPlanningFor": [] } })).skips("S", true), "владелец выключил пропуск");
}

#[test]
fn size_estimate_and_parse() {
    assert_eq!(parse_size(" s "), Some("S"));
    assert_eq!(parse_size("Большая"), Some("L"));
    assert_eq!(parse_size("huge"), None);
    assert_eq!(estimate_size("Опечатка в README", "исправить слово"), "S");
    assert_eq!(estimate_size("Поправить", "в web/src/App.tsx поменять заголовок"), "S");
    assert_eq!(estimate_size("Экспорт в PDF", "добавить экспорт отчёта"), "M");
    assert_eq!(estimate_size("Рефакторинг очереди", "разнести engine"), "L");
    assert_eq!(estimate_size("x", &"длинное описание ".repeat(120)), "L");
}

#[test]
fn paths_and_touches_parsing() {
    let p = paths_in_text("Поправь `desk-rs/src/board/engine.rs` и web/src/*.tsx, см. https://x.y/a/b; версия 1.2, дата 12/05.");
    assert_eq!(p, vec!["desk-rs/src/board/engine.rs".to_string(), "web/src/*.tsx".to_string()]);
    let env = paths_in_text("export RUSTUP_HOME=/home/u/.rustup CARGO_HOME=/home/u/.cargo PATH=/usr/lib/rustup/bin:$PATH; правь src/a.rs");
    assert_eq!(env, vec!["src/a.rs".to_string()]);
    assert_eq!(touches_from_report("План…\n**touches:** `src/a.rs`, src/b/*.rs\n"), vec!["src/a.rs".to_string(), "src/b/*.rs".to_string()]);
    assert_eq!(touches_from_report("Файлы: README.md"), vec!["README.md".to_string()]);
    assert!(touches_from_report("план без файлов").is_empty());
    assert_eq!(parse_touches(&json!("a.rs, ./b/c.rs")), vec!["a.rs".to_string(), "b/c.rs".to_string()]);
}

#[test]
fn overlap_by_glob_against_real_files() {
    let files: Vec<String> = ["src/board/engine.rs", "src/board/store.rs", "src/app.rs", "web/App.tsx"].iter().map(|s| s.to_string()).collect();
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(overlap(&v(&["src/board/*.rs"]), &v(&["src/board/store.rs"]), &files, Strictness::File), v(&["src/board/store.rs"]));
    assert!(overlap(&v(&["src/board/*.rs"]), &v(&["src/app.rs"]), &files, Strictness::File).is_empty());
    // Папка без шаблона — всё внутри; новый файл под шаблоном другой задачи — тоже пересечение.
    assert_eq!(overlap(&v(&["src/board"]), &v(&["src/board/engine.rs"]), &files, Strictness::File), v(&["src/board/engine.rs"]));
    assert_eq!(overlap(&v(&["src/board/new.rs"]), &v(&["src/board/*.rs"]), &files, Strictness::File), v(&["src/board/*.rs"]));
    // dir: соседние файлы одной папки пересекаются, file — нет.
    assert!(overlap(&v(&["src/board/engine.rs"]), &v(&["src/board/store.rs"]), &files, Strictness::File).is_empty());
    assert_eq!(overlap(&v(&["src/board/engine.rs"]), &v(&["src/board/store.rs"]), &files, Strictness::Dir), v(&["src/board/"]));
    assert!(overlap(&[], &v(&["a"]), &files, Strictness::Dir).is_empty(), "без оценки путей — не держим");
}

#[tokio::test]
async fn related_active_finds_the_task_already_in_that_area() {
    let e = env(2, false);
    let a = with_touches(&e, "A", &["src/board/engine.rs"]).await;
    let b = with_touches(&e, "B", &["src/board/engine.rs", "src/app.rs"]).await;
    let rel = |e: &Env| related_active(&e.desk.board.get("mega"), &task(e, &b), None, &HashMap::new(), Strictness::File);
    assert!(rel(&e).is_empty(), "в Backlog — не активна");
    e.desk.board.update_task("mega", &a, |t| t.status = "running".into()).unwrap();
    assert_eq!(rel(&e), vec![(task(&e, &a).number, vec!["src/board/engine.rs".to_string()])]);
    e.desk.board.update_task("mega", &a, |t| t.frozen = true).unwrap();
    assert!(rel(&e).is_empty(), "замороженная не в счёт");
}

#[test]
fn overlap_ignores_docs_and_words_that_are_not_repo_paths() {
    let files: Vec<String> = ["desk-rs/README.md", "desk-rs/src/render.rs", "web/claude-panel/Composer.tsx", "web/edit.ts"].iter().map(|s| s.to_string()).collect();
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // Общий README — не повод ждать (#152 ждал #145 18 минут).
    assert!(overlap(&v(&["desk-rs/README.md", "desk-rs/src/render.rs"]), &v(&["desk-rs/README.md"]), &files, Strictness::File).is_empty());
    // Слова из описания с «/» — не пути репозитория.
    assert!(overlap(&v(&["edit/delete", "Manjaro/Arch"]), &v(&["edit/delete", "Manjaro/Arch"]), &files, Strictness::File).is_empty());
    // Голое имя файла — файлы с этим именем; новый файл в существующей папке — держит.
    assert_eq!(overlap(&v(&["Composer.tsx"]), &v(&["web/claude-panel/Composer.tsx"]), &files, Strictness::File), v(&["web/claude-panel/Composer.tsx"]));
    assert_eq!(overlap(&v(&["desk-rs/src/new.rs"]), &v(&["desk-rs/src/new.rs"]), &files, Strictness::File), v(&["desk-rs/src/new.rs"]));
}

// ---------- очередь ----------

#[tokio::test]
async fn overlapping_tasks_serialize_and_others_run_in_parallel() {
    let e = env(3, false);
    let d = &e.desk;
    let a = with_touches(&e, "Первая", &["a.txt"]).await;
    let b = with_touches(&e, "Вторая", &["a.txt", "b.txt"]).await;
    let c = with_touches(&e, "Третья", &["c.txt"]).await;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    assert!(working(&task(&e, &a)) && task(&e, &a).sched.started);
    let r = engine::move_task(d, "mega", &b, "move_to_running", true).await.unwrap();
    assert_eq!(r["queued"], true, "общий a.txt — ждёт");
    let tb = task(&e, &b);
    assert_eq!(tb.phase_status.as_deref(), Some("queued"));
    let na = task(&e, &a).number;
    assert_eq!(tb.sched.wait.as_deref(), Some(format!("ждёт #{na}: пересекаются файлы a.txt").as_str()));
    assert!(tb.sched.held_since.is_some());
    // Без пересечения — параллельно, хотя B ждёт выше в очереди.
    engine::move_task(d, "mega", &c, "move_to_running", true).await.unwrap();
    assert!(working(&task(&e, &c)));
    // Куратор видит причину и пути в list_tasks.
    let caller = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Curator, chat: None };
    let list = mcp::call(d, &caller, "list_tasks", &json!({})).await.unwrap();
    let row = list.as_str().unwrap().lines().find(|l| l.contains(&format!(" {b} "))).unwrap().to_string();
    assert!(row.contains(&format!("wait: ждёт #{na}: пересекаются файлы a.txt")) && row.contains("touches: a.txt, b.txt"), "{row}");
    let list = mcp::call(d, &caller, "list_tasks", &json!({ "verbose": true })).await.unwrap();
    let row = list["tasks"].as_array().unwrap().iter().find(|t| t["id"] == b.as_str()).unwrap().clone();
    assert_eq!(row["touches"], json!(["a.txt", "b.txt"]));
    // Карточка доски — то же.
    let board = engine::board_json(d, "mega").await.unwrap();
    let card = board["tasks"].as_array().unwrap().iter().find(|t| t["id"] == b.as_str()).unwrap().clone();
    assert!(card["waitReason"].as_str().unwrap().starts_with(&format!("ждёт #{na}")));
    // A влилась (в Done) — B стартует сама.
    engine::move_task(d, "mega", &a, "move_to_done", true).await.unwrap();
    let tb = wait_for(&e, &b, working).await;
    assert!(tb.sched.wait.is_none() && tb.sched.held_since.is_none() && tb.sched.started);
}

#[tokio::test]
async fn real_diff_of_running_task_holds_the_queue() {
    let e = env(3, false);
    let d = &e.desk;
    // У A нет плана: держит то, что её ветка уже поменяла.
    let a = engine::create_task(d, "mega", new_task("Без плана")).await.unwrap().id;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    let wt = std::path::PathBuf::from(task(&e, &a).worktree.unwrap());
    std::fs::write(wt.join("a.txt"), "правка\n").unwrap();
    let b = with_touches(&e, "Про a.txt", &["*.txt"]).await;
    engine::move_task(d, "mega", &b, "move_to_running", true).await.unwrap();
    let tb = task(&e, &b);
    assert!(tb.sched.wait.as_deref().is_some_and(|w| w.contains("пересекаются файлы a.txt")), "{:?}", tb.sched);
    assert_eq!(task(&e, &a).sched.touched, vec!["a.txt".to_string()]);
}

#[tokio::test]
async fn task_without_edits_does_not_hold_paths_from_its_description() {
    let e = env(3, false);
    let d = &e.desk;
    // Ревью-отчёт: пути только в описании, правок и touches нет — никого не держит.
    let mut n = new_task("Ревью");
    n.description = "проверить a.txt и b.txt, ничего не менять".into();
    let a = engine::create_task(d, "mega", n).await.unwrap().id;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    assert!(task(&e, &a).sched.touches.is_empty() && task(&e, &a).sched.touched.is_empty());
    let b = with_touches(&e, "Правит a.txt", &["a.txt"]).await;
    let r = engine::move_task(d, "mega", &b, "move_to_running", true).await.unwrap();
    assert_eq!(r["queued"], false, "{:?}", task(&e, &b).sched);
    assert!(working(&task(&e, &b)));
}

#[tokio::test]
async fn starvation_override_starts_held_task_with_warning() {
    let e = env(3, false);
    let d = &e.desk;
    settings(&e, json!({ "scheduling": { "maxWaitMinutes": 120 } }));
    let a = with_touches(&e, "Первая", &["a.txt"]).await;
    let b = with_touches(&e, "Вторая", &["a.txt"]).await;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    engine::move_task(d, "mega", &b, "move_to_running", true).await.unwrap();
    assert_eq!(task(&e, &b).phase_status.as_deref(), Some("queued"));
    // Ждёт уже 3 часа — очередь пускает с предупреждением.
    let old = (chrono::Utc::now() - chrono::Duration::hours(3)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    d.board.update_task("mega", &b, |t| t.sched.held_since = Some(old.clone())).unwrap();
    engine::schedule(d, "mega").await;
    let tb = wait_for(&e, &b, working).await;
    assert!(tb.history.iter().any(|h| h.kind == "sched" && h.text.contains("ждала дольше 120 мин")), "{:#?}", tb.history);
    assert!(working(&task(&e, &a)), "A работает дальше");
    // Выключено — не держит вовсе.
    settings(&e, json!({ "scheduling": { "avoidOverlap": false } }));
    let c = with_touches(&e, "Третья", &["a.txt"]).await;
    engine::move_task(d, "mega", &c, "move_to_running", true).await.unwrap();
    assert!(working(&task(&e, &c)));
}

#[tokio::test]
async fn small_task_skips_planning_and_gate_still_runs() {
    let e = env(3, true);
    let d = &e.desk;
    settings(&e, json!({ "quality": { "checks": [{ "name": "проверка", "command": "true" }] } }));
    let t = engine::create_task(d, "mega", engine::NewTask { size: Some("S".into()), acceptance: "готово, когда a.txt поправлен".into(), ..new_task("Опечатка") }).await.unwrap();
    assert_eq!((t.size.as_deref(), t.sched.size_est.as_deref()), (Some("S"), None));
    let m = engine::create_task(d, "mega", new_task("Средняя")).await.unwrap();
    assert_eq!((m.size.as_deref(), m.sched.size_est.as_deref()), (None, Some("M")), "своего размера нет — оценка панели");
    let r = engine::move_task(d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    assert_eq!(r["status"], "running", "S — сразу Running");
    let x = task(&e, &t.id);
    assert!(x.sched.skipped_planning && x.history.iter().any(|h| h.text.contains("Planning пропущен")));
    let s = x.session_id.clone().unwrap();
    let first = e.fake.sent_to(&s)[0].clone();
    assert!(first.contains("Phase Running") && first.contains("plan on the go") && first.contains("готово, когда a.txt поправлен"), "{first}");
    // M — как раньше, Planning (с просьбой перечислить touches).
    let r = engine::move_task(d, "mega", &m.id, "move_to_planning", true).await.unwrap();
    assert_eq!(r["status"], "planning");
    let ms = task(&e, &m.id).session_id.unwrap();
    assert!(e.fake.sent_to(&ms)[0].contains("touches"));
    // Работа → Review → «готово»: ворота качества прогоняются (проверка проекта).
    let wt = std::path::PathBuf::from(x.worktree.unwrap());
    std::fs::write(wt.join("a.txt"), "b\n").unwrap();
    for args in [vec!["add", "."], vec!["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "fix"]] {
        assert!(desk_claude::command::std_command("git").current_dir(&wt).args(&args).status().unwrap().success());
    }
    e.fake.finish_turn(&s, "сделал");
    wait_for(&e, &t.id, |t| t.status == "review" && working(t)).await;
    e.fake.finish_turn(&s, "Проверено.\nИТОГ: готово");
    let done = wait_for(&e, &t.id, |t| t.status == "done").await;
    let q = done.quality.expect("ворота прогнаны");
    assert!(q.checks.iter().any(|c| c.name == "проверка" && c.ok), "{q:?}");
    // Итоги по размеру: S без Planning — отдельной строкой.
    let rows = size_stats(d, "mega");
    let row = rows.iter().find(|r| r.size == "S" && r.skipped_planning).unwrap();
    assert_eq!((row.tasks, row.done), (1, 1));
}

#[tokio::test]
async fn without_gate_checks_default_keeps_planning() {
    let e = env(3, false);
    let d = &e.desk;
    let t = engine::create_task(d, "mega", engine::NewTask { size: Some("S".into()), ..new_task("Опечатка") }).await.unwrap();
    let r = engine::move_task(d, "mega", &t.id, "move_to_planning", true).await.unwrap();
    assert_eq!(r["status"], "planning", "проверок в воротах нет — план остаётся");
    // Владелец включил явно — пропускается и без проверок.
    settings(&e, json!({ "scheduling": { "skipPlanningFor": ["S"] } }));
    let t2 = engine::create_task(d, "mega", engine::NewTask { size: Some("S".into()), ..new_task("Опечатка 2") }).await.unwrap();
    assert_eq!(engine::move_task(d, "mega", &t2.id, "move_to_planning", true).await.unwrap()["status"], "running");
}

#[tokio::test]
async fn project_max_parallel_overrides_global_limit() {
    let e = env(3, true);
    let d = &e.desk;
    settings(&e, json!({ "scheduling": { "maxParallel": 1 } }));
    assert_eq!(SchedConfig::limit(d, "mega"), 1, "у проекта свой потолок, общий — 3");
    let a = with_touches(&e, "Первая", &["a.txt"]).await;
    let b = with_touches(&e, "Вторая", &["b.txt"]).await;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    engine::move_task(d, "mega", &b, "move_to_running", true).await.unwrap();
    wait_for(&e, &a, working).await;
    assert_eq!(task(&e, &b).phase_status.as_deref(), Some("queued"), "второй агент проекта ждёт места");
    let board = engine::board_json(d, "mega").await.unwrap();
    assert_eq!(board["maxParallel"], 1);
    settings(&e, json!({}));
    assert_eq!(SchedConfig::limit(d, "mega"), 3, "без своего значения — общий потолок");
}

#[tokio::test]
async fn preplan_fills_extra_slot_then_promotes_when_slot_frees() {
    let e = env(1, true);
    let d = &e.desk;
    settings(&e, json!({ "scheduling": { "prePlanSlots": 1 } }));
    let a = with_touches(&e, "Занимает место", &["a.txt"]).await;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    let b = with_touches(&e, "Ждёт", &["b.txt"]).await;
    let c = with_touches(&e, "Тоже ждёт", &["c.txt"]).await;
    engine::move_task(d, "mega", &b, "move_to_planning", true).await.unwrap();
    engine::move_task(d, "mega", &c, "move_to_planning", true).await.unwrap();
    // B планирует в доп. слоте сразу (worktree создан заранее), C — ждёт: слот один.
    let tb = wait_for(&e, &b, working).await;
    assert!(tb.sched.preplan && tb.worktree.is_some());
    assert_eq!(task(&e, &c).phase_status.as_deref(), Some("queued"));
    let board = engine::board_json(d, "mega").await.unwrap();
    let card = board["tasks"].as_array().unwrap().iter().find(|t| t["id"] == b.as_str()).unwrap().clone();
    assert_eq!(card["prePlan"], true);
    assert_eq!(board["prePlanSlots"], 1);
    // План готов → автопуть в Running, места нет — «план готов, ждёт слота»; слот предплана — C.
    let sb = tb.session_id.unwrap();
    e.fake.finish_turn(&sb, "План: …");
    let tb = wait_for(&e, &b, |t| t.status == "running" && t.phase_status.as_deref() == Some("queued")).await;
    assert_eq!(tb.sched.wait.as_deref(), Some(PLAN_READY));
    assert!(!tb.sched.preplan);
    wait_for(&e, &c, |t| working(t) && t.sched.preplan).await;
    // A ушла в Done — B продолжает в той же сессии уже Running.
    engine::move_task(d, "mega", &a, "move_to_done", true).await.unwrap();
    let tb = wait_for(&e, &b, working).await;
    assert!(tb.sched.wait.is_none() && !tb.sched.preplan && tb.session_id.as_deref() == Some(sb.as_str()));
    assert!(e.fake.sent_to(&sb).last().unwrap().contains("Phase Running"));
}

#[tokio::test]
async fn preplan_respects_curator_pause() {
    let e = env(1, false);
    let d = &e.desk;
    settings(&e, json!({ "scheduling": { "prePlanSlots": 1 } }));
    d.board.memory.update("mega", &crate::board::memory::Agent::Curator, |m| m.auto.paused = true);
    let a = with_touches(&e, "Занимает место", &["a.txt"]).await;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    let b = with_touches(&e, "Ждёт", &["b.txt"]).await;
    engine::move_task(d, "mega", &b, "move_to_planning", true).await.unwrap();
    settle().await;
    engine::schedule(d, "mega").await;
    assert_eq!(task(&e, &b).phase_status.as_deref(), Some("queued"), "куратор на паузе — не планируем заранее");
}

#[tokio::test]
async fn preplan_touches_block_overlap() {
    let e = env(2, true);
    let d = &e.desk;
    settings(&e, json!({ "scheduling": { "prePlanSlots": 1 } }));
    let a = with_touches(&e, "Держит a.txt", &["a.txt"]).await;
    let c = with_touches(&e, "Держит c.txt", &["c.txt"]).await;
    engine::move_task(d, "mega", &a, "move_to_running", true).await.unwrap();
    engine::move_task(d, "mega", &c, "move_to_running", true).await.unwrap();
    let b = engine::create_task(d, "mega", new_task("Новая")).await.unwrap().id;
    engine::move_task(d, "mega", &b, "move_to_planning", true).await.unwrap();
    let tb = wait_for(&e, &b, |t| working(t) && t.sched.preplan).await;
    // Агент B в предплане записал план с touches — пересекается с A.
    let caller = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Task(b.clone()), chat: None };
    mcp::call(d, &caller, "plan_set", &json!({ "steps": ["Обработка a.txt исправлена и покрыта тестом"], "touches": ["a.txt"] })).await.unwrap();
    assert_eq!(task(&e, &b).sched.touches, vec!["a.txt".to_string()]);
    e.fake.finish_turn(&tb.session_id.unwrap(), "План готов");
    wait_for(&e, &b, |t| t.sched.wait.as_deref() == Some(PLAN_READY)).await;
    // C вышла — место есть, но B держит A (общий a.txt).
    engine::move_task(d, "mega", &c, "move_to_done", true).await.unwrap();
    let na = task(&e, &a).number;
    let tb = wait_for(&e, &b, |t| t.sched.wait.as_deref().is_some_and(|w| w.starts_with(&format!("ждёт #{na}")))).await;
    assert_eq!(tb.phase_status.as_deref(), Some("queued"));
    engine::move_task(d, "mega", &a, "move_to_done", true).await.unwrap();
    wait_for(&e, &b, working).await;
}

// ---------- подсказка размера решателем ----------

#[test]
fn size_verdict_only_when_sure_and_careful_with_s() {
    use crate::decide::{Pick, Source, Verdict};
    let v = |choice, confidence| Verdict { pick: Some(Pick { choice, confidence, source: Source::SelfReport, by: "t".into() }), sure: confidence >= crate::decide::THRESHOLD, errors: vec![] };
    assert_eq!(size_of_verdict(&v(Some(2), 0.7)), Some("L"));
    assert_eq!(size_of_verdict(&v(Some(1), 0.65)), Some("M"));
    assert_eq!(size_of_verdict(&v(Some(0), 0.7)), None, "S пропускает Planning — нужна уверенность выше");
    assert_eq!(size_of_verdict(&v(Some(0), 0.85)), Some("S"));
    assert_eq!(size_of_verdict(&v(Some(1), 0.4)), None);
    assert_eq!(size_of_verdict(&v(None, 0.9)), None);
    let q = size_question("Импорт из Jira", "API, статусы, UI");
    assert_eq!(q.options.len(), 3);
    assert!(q.context.contains("Импорт из Jira") && q.context.contains("API, статусы"));
}

/// Без размера — решатель уточняет оценку при заведении; со своим размером не спрашивается;
/// неуверенный и сломанный — оценка по словам.
#[tokio::test]
async fn size_hint_on_create_without_size() {
    use crate::decide::fake::{Broken, Fixed};
    let e = env(3, false);
    let d = e.desk.clone();
    let dd = d.paths.data_dir.clone();
    let l = Arc::new(Fixed::new(Some(2), 0.9));
    crate::decide::set_for_tests(&dd, l.clone());
    let t = engine::create_task(&d, "mega", new_task("Экспорт в PDF")).await.unwrap();
    assert_eq!(t.sched.size_est.as_deref(), Some("M"), "сразу — оценка по словам");
    let t = wait_for(&e, &t.id, |t| t.sched.size_est.as_deref() == Some("L")).await;
    assert!(t.size.is_none(), "свой размер не задан — это подсказка");
    assert!(t.history.iter().any(|h| h.kind == "size" && h.text.contains("подсказка L")), "{:?}", t.history);
    assert_eq!(l.calls(), 1);
    assert!(l.seen.lock().unwrap()[0].context.contains("Экспорт в PDF"));
    // Свой размер — решатель не спрашивается.
    let mut n = new_task("Экспорт в CSV");
    n.size = Some("M".into());
    let t2 = engine::create_task(&d, "mega", n).await.unwrap();
    settle().await;
    assert_eq!(l.calls(), 1);
    assert_eq!((task(&e, &t2.id).size.as_deref(), task(&e, &t2.id).sched.size_est.clone()), (Some("M"), None));
    // Неуверенный «S» и сломанный решатель — оценка по словам остаётся.
    for (dec, title) in [(Arc::new(Fixed::new(Some(0), 0.7)) as Arc<dyn crate::decide::Decider>, "Экспорт в XML"), (Arc::new(Broken), "Экспорт в JSON")] {
        crate::decide::set_for_tests(&dd, dec);
        let t = engine::create_task(&d, "mega", new_task(title)).await.unwrap();
        settle().await;
        assert_eq!(task(&e, &t.id).sched.size_est.as_deref(), Some("M"), "{title}");
    }
}
