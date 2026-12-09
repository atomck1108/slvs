//! Ворота качества: проверки проекта, независимое ревью, синхронизация с базой, перезапуск на
//! другой модели, критерии готовности в промптах.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::claude_api::{ClaudeBackend, PermissionMode};

use super::quality::{self, QualityConfig, ReviewMode};
use super::store::Task;
use super::tests::{env_board, new_task, settle, Env};
use super::engine;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = desk_claude::command::std_command("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Автопуть и настройки качества проекта `mega` (как их пишет страница настроек — в `projects.json`).
fn env_q(quality: Value) -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": true, "autoMergeRetries": 1, "notifyDone": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega", "quality": quality }] }).to_string()).unwrap();
    e
}

fn task(e: &Env, id: &str) -> Task {
    e.desk.board.task("mega", id).unwrap()
}

fn sid(e: &Env, id: &str) -> String {
    task(e, id).session_id.unwrap()
}

async fn wait_task(e: &Env, id: &str, ok: impl Fn(&Task) -> bool) -> Task {
    for _ in 0..150 {
        settle().await;
        let t = task(e, id);
        if ok(&t) {
            return t;
        }
    }
    let t = task(e, id);
    panic!("задача не дошла: {} {:?} {:?}\n{:#?}", t.status, t.phase_status, t.blocked_reason, t.history.iter().rev().take(8).collect::<Vec<_>>());
}

fn commit_in_worktree(e: &Env, id: &str, file: &str, text: &str) {
    let wt = PathBuf::from(task(e, id).worktree.unwrap());
    std::fs::write(wt.join(file), text).unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "работа"]);
}

fn logged(t: &Task, kind: &str) -> Vec<String> {
    t.history.iter().filter(|h| h.kind == kind).map(|h| h.text.clone()).collect()
}

/// Задача в Running, агент сделал работу и сказал «готово»: дальше — ворота.
async fn to_review_ready(e: &Env, id: &str) {
    let s = sid(e, id);
    e.fake.finish_turn(&s, "сделал");
    wait_task(e, id, |t| t.status == "review").await;
    e.fake.finish_turn(&s, "Проверено.\nИТОГ: готово");
}

#[tokio::test]
async fn failed_check_returns_to_running_and_passing_check_merges() {
    let e = env_q(json!({ "checks": [{ "name": "файл", "command": "pwd; test -f ok.txt || { echo НЕТ ok.txt; exit 3; }", "timeout": 30 }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("проверки")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    let back = wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    let s = sid(&e, &t.id);
    let msg = e.fake.sent_to(&s).last().cloned().unwrap();
    assert!(msg.contains("Проверки панели") && msg.contains("НЕТ ok.txt") && msg.contains("код 3"), "{msg}");
    // Проверка шла в worktree задачи, не в основном дереве.
    let wt = back.worktree.clone().unwrap();
    assert!(msg.contains(&wt), "pwd проверки — worktree: {msg}");
    assert!(!e.repo.join("b.txt").exists(), "не влита");
    let run = back.quality.clone().unwrap();
    assert_eq!((run.status.as_str(), run.checks.len(), run.checks[0].ok), ("fail", 1, false));
    assert!(logged(&back, "check").iter().any(|l| l.contains("упала (код 3)")));
    assert!(logged(&back, "presync").iter().any(|l| l.contains("уже содержит main")));

    // В main за это время другой файл — перед проверками он вливается в ветку задачи сам.
    std::fs::write(e.repo.join("m.txt"), "m\n").unwrap();
    git(&e.repo, &["add", "."]);
    git(&e.repo, &["commit", "-q", "-m", "main"]);
    commit_in_worktree(&e, &t.id, "ok.txt", "ok\n");
    to_review_ready(&e, &t.id).await;
    let done = wait_task(&e, &t.id, |t| t.status == "done").await;
    assert!(e.repo.join("b.txt").exists() && e.repo.join("ok.txt").exists(), "проверка прошла — влита");
    assert!(logged(&done, "presync").iter().any(|l| l.contains("main влита в ветку задачи")));
    assert!(logged(&done, "check").iter().any(|l| l.contains("файл: прошла")));
    assert_eq!(done.quality.unwrap().status, "ok");
}

#[tokio::test]
async fn check_skipped_when_only_if_paths_untouched() {
    let e = env_q(json!({ "checks": [{ "name": "веб", "command": "exit 1", "onlyIf": "web/**" }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("мимо веба")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    let done = wait_task(&e, &t.id, |t| t.status == "done").await;
    assert!(done.quality.unwrap().checks[0].skipped);
}

#[tokio::test]
async fn independent_review_rejects_with_problems() {
    let e = env_q(json!({ "independentReview": { "mode": "always", "model": "rev-model", "maxTokens": 20000 } }));
    let d = e.desk.clone();
    let mut n = new_task("ревью");
    n.acceptance = "готово, когда есть b.txt с текстом b".into();
    let t = engine::create_task(&d, "mega", n).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    // Ревьюер — отдельная сессия: только чтение, режим dontAsk, своя модель.
    let mut rev = None;
    for _ in 0..100 {
        settle().await;
        let created = e.fake.created.lock().unwrap().clone();
        if let Some(i) = created.iter().position(|c| c.title.starts_with("Ревью")) {
            let s = format!("s{i}");
            if !e.fake.sent_to(&s).is_empty() {
                rev = Some((s, created[i].clone()));
                break;
            }
        }
    }
    let (rs, req) = rev.expect("сессия ревьюера");
    assert_eq!(req.model.as_deref(), Some("rev-model"));
    assert_eq!(req.permission_mode, Some(PermissionMode::DontAsk));
    assert_eq!(req.setup.allowed_tools, quality::REVIEW_TOOLS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(req.setup.disallowed_tools.iter().any(|t| t == "Edit") && req.setup.trusted_roots.is_empty() && req.setup.mcp_configs.is_empty());
    assert_eq!(req.setup.cwd, task(&e, &t.id).worktree.unwrap());
    assert!(req.setup.env.iter().any(|(k, _)| k == "CLAUDE_CODE_MAX_OUTPUT_TOKENS"));
    let prompt = e.fake.sent_to(&rs).remove(0);
    assert!(prompt.contains("готово, когда есть b.txt") && prompt.contains("+b") && prompt.contains("\"ok\""), "{prompt}");
    e.fake.finish_turn(&rs, r#"```json
{"ok": false, "problems": ["нет теста на b.txt"], "severity": "major"}
```"#);
    let back = wait_task(&e, &t.id, |t| t.status == "running" && t.returns == 1).await;
    let msg = e.fake.sent_to(&sid(&e, &t.id)).last().cloned().unwrap();
    assert!(msg.contains("Независимое ревью") && msg.contains("нет теста на b.txt"), "{msg}");
    assert!(logged(&back, "review").iter().any(|l| l.contains("отклонено") && l.contains("rev-model")));
    let r = back.quality.unwrap().review.unwrap();
    assert_eq!((r.ok, r.severity.as_str()), (false, "major"));
    assert_eq!(e.fake.session(&rs).unwrap().status, crate::claude_api::SessionStatus::Closed, "сессия ревьюера закрыта");
    assert!(!e.repo.join("b.txt").exists());
}

#[tokio::test]
async fn presync_conflict_goes_back_to_agent_before_checks() {
    let e = env_q(json!({ "checks": [{ "name": "не должна идти", "command": "exit 1" }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("конфликт")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "a.txt", "из задачи\n");
    std::fs::write(e.repo.join("a.txt"), "из main\n").unwrap();
    git(&e.repo, &["commit", "-q", "-am", "main"]);
    to_review_ready(&e, &t.id).await;
    let back = wait_task(&e, &t.id, |t| t.merge_attempts == 1 && t.status == "running").await;
    let msg = e.fake.sent_to(&sid(&e, &t.id)).last().cloned().unwrap();
    assert!(msg.contains("конфликт") && msg.contains("a.txt") && msg.contains("git merge main"), "{msg}");
    assert!(logged(&back, "presync").iter().any(|l| l.contains("конфликт с main")));
    assert!(logged(&back, "check").is_empty(), "проверки после конфликта не идут");
    assert_eq!(back.returns, 0, "конфликт — не возврат с ревью");
    let wt = PathBuf::from(back.worktree.unwrap());
    assert!(git(&wt, &["status", "--porcelain"]).is_empty(), "слияние в worktree отменено");
    assert_eq!(std::fs::read_to_string(e.repo.join("a.txt")).unwrap(), "из main\n", "main не тронут");
}

#[tokio::test]
async fn second_return_restarts_on_other_model_and_third_stops() {
    let e = env_q(json!({ "checks": [{ "name": "всегда красная", "command": "echo сломано; exit 1" }], "retryModels": ["model-a", "model-b"], "retryOtherModelAfter": 2, "maxReturns": 2 }));
    let d = e.desk.clone();
    let mut n = new_task("ретрай");
    n.model = Some("model-a".into());
    let t = engine::create_task(&d, "mega", n).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let first = sid(&e, &t.id);
    assert_eq!(task(&e, &t.id).launched_model.as_deref(), Some("model-a"));
    to_review_ready(&e, &t.id).await;
    wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    assert_eq!(sid(&e, &t.id), first, "первый возврат — та же сессия");
    to_review_ready(&e, &t.id).await;
    let second = wait_task(&e, &t.id, |t| t.returns == 2 && t.status == "running" && t.session_id.as_deref() != Some(first.as_str())).await;
    assert_eq!(second.retry_model.as_deref(), Some("model-b"));
    assert_eq!(second.launched_model.as_deref(), Some("model-b"));
    let created = e.fake.created.lock().unwrap().last().cloned().unwrap();
    assert_eq!((created.model.as_deref(), created.resume.as_deref()), (Some("model-b"), Some(format!("sdk-{first}").as_str())), "та же беседа, другая модель");
    assert!(logged(&second, "retry").iter().any(|l| l.contains("model-b")));
    let msg = e.fake.sent_to(&sid(&e, &t.id)).last().cloned().unwrap();
    assert!(msg.contains("другой модели (model-b)") && msg.contains("сломано"), "{msg}");
    // Третий провал — стоп и сводка куратору.
    to_review_ready(&e, &t.id).await;
    let stuck = wait_task(&e, &t.id, |t| t.phase_status.as_deref() == Some("blocked")).await;
    assert_eq!(stuck.returns, 3);
    assert!(stuck.blocked_reason.clone().unwrap().contains("встала"));
    assert!(logged(&stuck, "retry").iter().any(|l| l.contains("встала")));
    let inbox: Vec<String> = e.fake.sent.lock().unwrap().iter().map(|(_, m)| m.clone()).filter(|m| m.contains("не проходит ворота качества")).collect();
    let curator_saw = !inbox.is_empty() || d.board.get("mega").curator.inbox.iter().any(|h| h.text.contains("не проходит ворота качества"));
    assert!(curator_saw, "куратору — сводка");
    assert_eq!(stuck.quality.unwrap().reasons.len(), 3);
}

/// Два «не готово» подряд из-за недоступного шелла — задача встаёт с понятной причиной куратору,
/// без третьего возврата и без перезапуска на другой модели.
#[tokio::test]
async fn repeated_no_shell_verdict_stops_task_instead_of_returns() {
    let e = env_q(json!({ "maxReturns": 5, "retryOtherModelAfter": 2, "retryModels": ["model-b"] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("без шелла")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let s = sid(&e, &t.id);
    let verdict = |e: &Env, s: &str| e.fake.finish_turn(s, "Не могу проверить.\nИТОГ: не готово — Bash: cannot run on the gateway host, проверки не запустить");
    e.fake.finish_turn(&s, "сделал");
    wait_task(&e, &t.id, |t| t.status == "review").await;
    verdict(&e, &s);
    wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    e.fake.finish_turn(&s, "сделал");
    wait_task(&e, &t.id, |t| t.status == "review").await;
    verdict(&e, &s);
    let stuck = wait_task(&e, &t.id, |t| t.phase_status.as_deref() == Some("blocked")).await;
    assert_eq!((stuck.returns, stuck.status.as_str()), (2, "review"), "третьего возврата нет");
    assert!(stuck.blocked_reason.clone().unwrap().contains("нет шелла/инструментов"), "{:?}", stuck.blocked_reason);
    assert_eq!(stuck.retry_model, None, "на другую модель не перезапускали");
    assert_eq!(sid(&e, &t.id), s);
    let note = |m: &str| m.contains("нет шелла или инструментов") && m.contains("новая сессия");
    let curator_saw = e.fake.sent.lock().unwrap().iter().any(|(_, m)| note(m)) || d.board.get("mega").curator.inbox.iter().any(|h| note(&h.text));
    assert!(curator_saw, "куратору — причина");
}

#[test]
fn no_tools_reason_matches_shell_and_tools_failures_only() {
    assert!(quality::no_tools_reason("ревью: не готово — Bash: cannot run on the gateway host"));
    assert!(quality::no_tools_reason("ревью: не готово — нет шелла, MCP недоступен"));
    assert!(!quality::no_tools_reason("ревью: не готово — нет теста на b.txt"));
    assert!(!quality::no_tools_reason("check: проверка «cargo test» упала (код 101)"));
}

#[test]
fn config_defaults_globs_verdict_and_suggestions() {
    let q = QualityConfig::from_value(&Value::Null);
    assert!(q.checks.is_empty() && q.presync && q.review.mode == ReviewMode::Off);
    assert_eq!((q.retry_other_model_after, q.max_returns), (2, 2));
    let q = QualityConfig::from_value(&json!({ "checks": [{ "command": "cargo test", "timeout": 5, "onlyIf": "src/**, *.rs" }, { "name": "пусто" }], "independentReview": "big", "maxReturns": 4 }));
    assert_eq!(q.checks.len(), 1);
    assert_eq!((q.checks[0].name.as_str(), q.checks[0].timeout.as_secs(), q.checks[0].only_if.len()), ("cargo test", 5, 2));
    assert_eq!((q.review.mode, q.max_returns), (ReviewMode::Big, 4));

    let f = |p: &str, file: &str| quality::any_match(&[p.to_string()], &[file.to_string()]);
    assert!(f("desk-rs/**", "desk-rs/crates/a.rs") && !f("desk-rs/**", "web/a.ts"));
    assert!(f("*.rs", "a/b/c.rs") && !f("src/*.rs", "src/a/b.rs") && f("src/**/*.rs", "src/b.rs") && f("src/", "src/x/y"));

    assert_eq!(quality::parse_verdict("вот: {\"ok\": true, \"problems\": [], \"severity\": \"none\"}").map(|r| r.ok), Some(true));
    assert!(quality::parse_verdict("без json").is_none());
    assert!(quality::parse_verdict("{\"problems\": []}").is_none(), "ok обязателен");
    assert_eq!(quality::tail("абвгд", 3), "…вгд");

    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    std::fs::write(r.join("Cargo.toml"), "[workspace]").unwrap();
    std::fs::create_dir_all(r.join("web")).unwrap();
    std::fs::write(r.join("web/package.json"), r#"{"scripts":{"typecheck":"tsc","test":"vitest"}}"#).unwrap();
    std::fs::write(r.join("web/yarn.lock"), "").unwrap();
    std::fs::create_dir_all(r.join("game/tests")).unwrap();
    std::fs::write(r.join("game/project.godot"), "").unwrap();
    std::fs::write(r.join("game/tests/smoke_test.tscn"), "").unwrap();
    let s = quality::suggest(r);
    let cmds: Vec<&str> = s.iter().map(|x| x.command.as_str()).collect();
    assert!(cmds.contains(&"cargo test --workspace -q"), "{cmds:?}");
    assert!(cmds.contains(&"cd web && yarn typecheck") && cmds.contains(&"cd web && yarn test"), "{cmds:?}");
    assert!(cmds.contains(&"cd game && godot --headless --path . res://tests/smoke_test.tscn"), "{cmds:?}");
    assert_eq!(s.iter().find(|x| x.command == "cd web && yarn test").unwrap().only_if.as_deref(), Some("web/**"));
}

#[tokio::test]
async fn check_timeout_kills_the_command() {
    let tmp = tempfile::tempdir().unwrap();
    let c = quality::Check { name: "долгая".into(), command: "echo начало; sleep 30".into(), timeout: std::time::Duration::from_secs(1), ..Default::default() };
    let started = std::time::Instant::now();
    let r = quality::run_check(tmp.path(), &c, &[("QX".into(), "1".into())]).await;
    assert!(started.elapsed().as_secs() < 10);
    assert!(!r.ok && r.timed_out && r.tail.contains("начало") && r.tail.contains("таймаут"), "{r:?}");
    let ok = quality::run_check(tmp.path(), &quality::Check { command: "echo $QX".into(), ..c }, &[("QX".into(), "окружение".into())]).await;
    assert!(ok.ok && ok.tail.contains("окружение"), "{ok:?}");
}

fn sent_total(e: &Env) -> usize {
    e.fake.sent.lock().unwrap().len()
}

/// Проверка из прежнего прогона ворот провалилась уже после слияния: задача остаётся в Done, в
/// журнале — запись, что итог не применён; возврата и перезапуска агента нет. Куратор, пока ворота
/// идут, второй прогон не начинает; перед уборкой worktree идущая проверка гасится (Linux).
#[tokio::test]
async fn late_check_failure_after_merge_keeps_task_done() {
    let flags = tempfile::tempdir().unwrap();
    let (started, go) = (flags.path().join("started"), flags.path().join("go"));
    let cmd = format!("touch '{}'; while [ ! -f '{}' ]; do sleep 0.1; done; echo ПОЗДНИЙ ПРОВАЛ; exit 2", started.display(), go.display());
    let e = env_q(json!({ "flakyRetries": 0, "checks": [{ "name": "долгая", "command": cmd, "timeout": 120 }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("поздний провал")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    wait_task(&e, &t.id, |t| t.phase_status.as_deref() == Some(quality::CHECKING) && started.exists()).await;

    // Куратор: ворота уже идут — второй прогон не начинается, задача не вливается.
    let busy = engine::move_task(&d, "mega", &t.id, "move_to_done_and_merge", false).await.unwrap();
    assert_eq!((busy["ok"].as_bool(), busy["busy"].as_bool()), (Some(false), Some(true)), "{busy}");
    assert_eq!(task(&e, &t.id).status, "review");

    // Владелец вливает сам, пока проверка ещё идёт.
    let sent = sent_total(&e);
    let r = engine::move_task(&d, "mega", &t.id, "move_to_done_and_merge", true).await.unwrap();
    assert_eq!(r["merged"].as_bool(), Some(true), "{r}");
    assert!(e.repo.join("b.txt").exists());
    let killed = logged(&task(&e, &t.id), "gate").iter().any(|l| l.contains("остановлено проверок: 1"));
    if cfg!(target_os = "linux") {
        assert!(killed, "на Linux проверка гасится до уборки worktree");
    }
    // Не погашена (нет /proc) — пусть доиграет и провалится.
    std::fs::write(&go, "").unwrap();

    wait_task(&e, &t.id, |t| logged(t, "gate").iter().any(|l| l.contains("не применён"))).await;
    for _ in 0..5 {
        settle().await;
    }
    let done = task(&e, &t.id);
    assert_eq!(done.status, "done", "{:#?}", done.history);
    assert_eq!(done.returns, 0);
    assert!(done.phase_status.is_none() && done.gate.is_none() && done.worktree.is_none(), "{done:?}");
    assert!(!done.history.iter().any(|h| h.text.contains("обратно в Running")), "{:#?}", done.history);
    assert!(done.quality.as_ref().is_none_or(|q| q.reasons.is_empty()), "возврат не записан: {:?}", done.quality);
    assert_eq!(sent_total(&e), sent, "агенту ничего не отправлено");
}

/// Проверка упала, потому что её рабочая папка исчезла (`uv_cwd`): не возврат, задача стоит на месте.
#[tokio::test]
async fn check_failing_on_vanished_cwd_is_not_a_return() {
    let msg = "Error: ENOENT: process.cwd failed with error no such file or directory, uv_cwd";
    let e = env_q(json!({ "checks": [{ "name": "веб", "command": format!("echo '{msg}'; exit 1"), "timeout": 30 }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("папка пропала")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    let sent = sent_total(&e);
    let t2 = wait_task(&e, &t.id, |t| logged(t, "gate").iter().any(|l| l.contains("рабочая папка задачи"))).await;
    for _ in 0..5 {
        settle().await;
    }
    let t2 = task(&e, &t2.id);
    assert_eq!((t2.status.as_str(), t2.returns, t2.phase_status.as_deref()), ("review", 0, Some("ready")), "{:#?}", t2.history);
    let run = t2.quality.clone().unwrap();
    assert_eq!(run.status, "interrupted");
    assert!(run.checks.len() == 1 && run.checks[0].cwd_lost, "проверка один раз, без повтора: {run:?}");
    assert!(run.reasons.is_empty());
    assert!(!e.repo.join("b.txt").exists(), "не влита");
    assert_eq!(sent_total(&e), sent, "агенту ничего не отправлено");
}

#[tokio::test]
async fn run_check_marks_vanished_cwd() {
    let tmp = tempfile::tempdir().unwrap();
    let c = quality::Check { name: "x".into(), command: "exit 1".into(), timeout: std::time::Duration::from_secs(30), ..Default::default() };
    let plain = quality::run_check(tmp.path(), &c, &[]).await;
    assert!(!plain.ok && !plain.cwd_lost, "обычный провал: {plain:?}");
    let node = quality::run_check(tmp.path(), &quality::Check { command: "echo 'ENOENT: process.cwd failed … uv_cwd'; exit 1".into(), ..c.clone() }, &[]).await;
    assert!(node.cwd_lost, "{node:?}");
    let gone = tmp.path().join("gone");
    let missing = quality::run_check(&gone, &c, &[]).await;
    assert!(!missing.ok && missing.cwd_lost, "папки нет: {missing:?}");
    std::fs::create_dir(&gone).unwrap();
    let removed = quality::run_check(&gone, &quality::Check { command: "rm -rf \"$PWD\"; exit 1".into(), ..c }, &[]).await;
    assert!(!removed.ok && removed.cwd_lost, "папку убрали во время проверки: {removed:?}");
}

#[tokio::test]
async fn known_red_failure_passes_new_one_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let out = |files: &[&str]| {
        let lines: String = files.iter().map(|f| format!("echo ' FAIL  {f} > t'; ")).collect();
        format!("{lines}echo ' Test Files  {} failed | 5 passed (7)'; exit 1", files.len())
    };
    let q = quality::QualityConfig::from_value(&json!({ "checks": [
        { "name": "тесты", "command": out(&["src/old.test.ts"]), "repo": "server" },
        { "name": "админка", "command": "exit 1", "repo": "admin" }
    ], "knownRed": { "server": ["src/old.test.ts"] } }));
    let checks = q.checks_for("server");
    assert_eq!(checks.len(), 1, "проверка чужого репозитория не идёт");
    let r = quality::run_check(tmp.path(), &checks[0], &[]).await;
    assert!(r.ok && r.known_red == ["src/old.test.ts"], "{r:?}");
    let new = quality::Check { command: out(&["src/old.test.ts", "src/new.test.ts"]), ..checks[0].clone() };
    assert!(!quality::run_check(tmp.path(), &new, &[]).await.ok, "новое падение держит слияние");
}
