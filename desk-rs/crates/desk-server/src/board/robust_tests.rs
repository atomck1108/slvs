//! Ворота после перезапуска панели, нестабильные проверки, вопросы владельцу пачками, карточки
//! правил на телефоне, правила из чата.
#![cfg_attr(not(unix), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::{json, Value};

use crate::approvals::{ApprovalKind, ApprovalState};
use crate::claude_api::{ApprovalRequest, ClaudeBackend, CreateSession, PermissionAnswer, SessionStatus, StoredSession};

use super::decisions::{self, Question, Target};
use super::gate_resume::{self, GateState};
use super::memory::{Agent, Step};
use super::store::Task;
use super::tests::{env_board, new_task, settle, Env};
use super::{engine, flaky, quality};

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

/// Автопуть и запись проекта `mega` в `projects.json` (как её пишет страница настроек).
fn env_p(entry: Value) -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": true, "autoMergeRetries": 1, "notifyDone": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let mut p = json!({ "id": "mega", "name": "Mega" });
    for (k, v) in entry.as_object().unwrap() {
        p[k] = v.clone();
    }
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
    e
}

fn env_q(quality: Value) -> Env {
    env_p(json!({ "quality": quality }))
}

fn task(e: &Env, id: &str) -> Task {
    e.desk.board.task("mega", id).unwrap()
}

fn sid(e: &Env, id: &str) -> String {
    task(e, id).session_id.unwrap()
}

async fn wait_task(e: &Env, id: &str, ok: impl Fn(&Task) -> bool) -> Task {
    for _ in 0..200 {
        settle().await;
        let t = task(e, id);
        if ok(&t) {
            return t;
        }
    }
    let t = task(e, id);
    panic!("задача не дошла: {} {:?} {:?} {:?}\n{:#?}", t.status, t.phase_status, t.blocked_reason, t.gate, t.history.iter().rev().take(10).collect::<Vec<_>>());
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

async fn to_review_ready(e: &Env, id: &str) {
    let s = sid(e, id);
    e.fake.finish_turn(&s, "сделал");
    wait_task(e, id, |t| t.status == "review").await;
    e.fake.finish_turn(&s, "Проверено.\nИТОГ: готово");
}

/// Задача с работой в ветке; панель «упала» посреди ворот на этапе `stage`.
async fn task_cut_at(e: &Env, stage: &str, gate: impl FnOnce(&mut GateState)) -> String {
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("ворота")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(e, &t.id, "b.txt", "b\n");
    let mut g = GateState { stage: stage.into(), attempt: 1, started_at: super::store::now(), ..GateState::default() };
    gate(&mut g);
    d.board
        .update_task("mega", &t.id, |t| {
            t.status = "review".into();
            t.phase_status = Some(quality::CHECKING.into());
            t.gate = Some(g);
        })
        .unwrap();
    t.id
}

fn plan_has_gate(e: &Env, id: &str) -> bool {
    crate::resume::plan(&e.desk, None, chrono::Utc::now()).iter().any(|a| matches!(a, crate::resume::Action::Gate { task, .. } if task == id))
}

// ---------- 3. ворота после перезапуска ----------

#[cfg(unix)]
#[tokio::test]
async fn restart_mid_check_kills_leftover_group_and_reruns_gate() {
    let e = env_q(json!({ "checks": [{ "name": "быстрая", "command": "true" }] }));
    // Проверка от прошлого запуска панели ещё жива: своя группа процессов.
    let mut child = {
        use std::os::unix::process::CommandExt;
        desk_claude::command::std_command("sleep").arg("60").env(gate_resume::CHECK_MARK, "1").process_group(0).spawn().unwrap()
    };
    let pgid = child.id() as i32;
    // Под нагрузкой /proc нового процесса может показать метку не сразу.
    let t0 = std::time::Instant::now();
    while !gate_resume::group_alive(pgid) && t0.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(gate_resume::group_alive(pgid));
    // Чужая группа (без метки) и своя группа теста не гасятся никогда. Метку убираем явно: в воротах
    // панели сам `cargo test` идёт помеченной проверкой, и без `env_remove` её наследует и «чужой».
    let mut stranger = {
        use std::os::unix::process::CommandExt;
        desk_claude::command::std_command("sleep").arg("60").env_remove(gate_resume::CHECK_MARK).process_group(0).spawn().unwrap()
    };
    // Проверяем уже после exec (до него /proc показывает окружение теста).
    let t0 = std::time::Instant::now();
    while std::fs::read_to_string(format!("/proc/{}/comm", stranger.id())).map_or(true, |c| c.trim() != "sleep") && t0.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!gate_resume::kill_group(stranger.id() as i32), "без метки — не наша группа");
    assert!(stranger.try_wait().unwrap().is_none(), "чужой процесс жив");
    let _ = stranger.kill();
    let _ = stranger.wait();
    let id = task_cut_at(&e, "checks", |g| g.pgids = vec![pgid]).await;
    engine::recover(&e.desk);
    let st = child.wait().unwrap();
    assert!(!st.success(), "группа погашена");
    assert!(!gate_resume::group_alive(pgid), "в группе никого");
    let t = task(&e, &id);
    assert_eq!(t.phase_status.as_deref(), Some("ready"), "не «агент вышел»");
    let g = t.gate.clone().unwrap();
    assert_eq!((g.interrupted.as_deref(), g.pgids.len()), (Some("checks"), 0));
    assert!(t.blocked_reason.unwrap().contains("остановлено проверок: 1"));
    assert!(plan_has_gate(&e, &id), "продолжение после перезапуска гонит ворота заново");
    assert!(gate_resume::resume(&e.desk, "mega", &id).await.unwrap());
    let done = wait_task(&e, &id, |t| t.status == "done").await;
    assert!(e.repo.join("b.txt").exists(), "ворота прошли заново — влита");
    assert!(done.gate.is_none(), "состояние ворот убрано");
    assert!(logged(&done, "gate").iter().any(|l| l.contains("этапе checks") && l.contains("попытка 2")), "{:?}", logged(&done, "gate"));
    assert!(logged(&done, "check").iter().any(|l| l.contains("быстрая: прошла")));
}

#[tokio::test]
async fn running_gate_records_stage_and_check_process_group() {
    let e = env_q(json!({ "checks": [{ "name": "долгая", "command": "sleep 2" }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("этап")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    let mid = wait_task(&e, &t.id, |t| t.gate.as_ref().is_some_and(|g| g.stage == "checks" && !g.pgids.is_empty())).await;
    let g = mid.gate.unwrap();
    assert_eq!(g.attempt, 1);
    assert!(gate_resume::group_alive(g.pgids[0]), "в файле доски — живая группа проверки");
    let done = wait_task(&e, &t.id, |t| t.status == "done").await;
    assert!(done.gate.is_none());
}

#[tokio::test]
async fn restart_mid_review_cleans_orphan_reviewer_and_reviews_again() {
    let e = env_q(json!({ "independentReview": { "mode": "always", "model": "rev-model" } }));
    let d = e.desk.clone();
    let backend = d.claude();
    let mut cut_id = String::new();
    let id = task_cut_at(&e, "review", |_| {}).await;
    cut_id.push_str(&id);
    // Сессия ревьюера прошлого прогона: открыта и записана в список чатов.
    let mut req = e.fake.created.lock().unwrap()[0].clone();
    req.task_key = Some(quality::review_key(&id));
    req.title = "Ревью · ворота".into();
    let old = backend.create_session(CreateSession { ..req }).await.unwrap();
    e.fake.stored.lock().unwrap().push(StoredSession {
        sdk_session_id: "sdk-old-review".into(),
        project_id: "mega".into(),
        task_key: Some(quality::review_key(&id)),
        cwd: None,
        coordinator: None,
        title: "Ревью · ворота".into(),
        created_at: "t".into(),
        last_active_at: "t".into(),
    });
    d.board.update_task("mega", &id, |t| t.gate.as_mut().unwrap().review_session = Some(old.id.clone())).unwrap();
    engine::recover(&d);
    assert_eq!(task(&e, &cut_id).gate.unwrap().interrupted.as_deref(), Some("review"));
    let resumed = tokio::spawn({
        let d = d.clone();
        let id = id.clone();
        async move { gate_resume::resume(&d, "mega", &id).await.unwrap() }
    });
    // Новый ревьюер: прошлый закрыт и убран из списка чатов.
    let mut rev = None;
    for _ in 0..150 {
        settle().await;
        let created = e.fake.created.lock().unwrap().clone();
        if let Some(i) = created.iter().rposition(|c| c.task_key.as_deref() == Some(quality::review_key(&id).as_str())) {
            let s = format!("s{i}");
            if s != old.id && !e.fake.sent_to(&s).is_empty() {
                rev = Some(s);
                break;
            }
        }
    }
    let rs = rev.expect("новый ревьюер");
    assert_eq!(e.fake.session(&old.id).unwrap().status, SessionStatus::Closed, "осиротевший ревьюер закрыт");
    assert!(e.fake.stored.lock().unwrap().iter().all(|s| s.sdk_session_id != "sdk-old-review"), "и убран из чатов");
    e.fake.finish_turn(&rs, r#"{"ok": true, "problems": [], "severity": "none"}"#);
    assert!(resumed.await.unwrap());
    let done = wait_task(&e, &id, |t| t.status == "done").await;
    assert!(logged(&done, "gate").iter().any(|l| l.contains("ревьюера убрана")), "{:?}", logged(&done, "gate"));
    assert!(e.repo.join("b.txt").exists());
}

#[tokio::test]
async fn restart_mid_merge_aborts_half_merge_and_retries() {
    let e = env_q(json!({ "checks": [{ "name": "быстрая", "command": "true" }] }));
    let id = task_cut_at(&e, "merge", |_| {}).await;
    let branch = task(&e, &id).branch.unwrap();
    // Слияние в основном дереве оборвалось на полпути: MERGE_HEAD от ветки задачи, файлы в индексе.
    git(&e.repo, &["merge", "--no-ff", "--no-commit", &branch]);
    assert!(e.repo.join(".git/MERGE_HEAD").exists());
    engine::recover(&e.desk);
    assert!(!e.repo.join(".git/MERGE_HEAD").exists(), "недоделанное слияние отменено");
    assert!(git(&e.repo, &["status", "--porcelain"]).is_empty(), "основное дерево чистое");
    let t = task(&e, &id);
    assert!(t.blocked_reason.unwrap().contains("отменено"));
    gate_resume::resume(&e.desk, "mega", &id).await.unwrap();
    let done = wait_task(&e, &id, |t| t.status == "done").await;
    assert!(e.repo.join("b.txt").exists(), "слияние повторено");
    assert!(git(&e.repo, &["log", "-1", "--format=%s"]).contains("Задача"));
    assert!(done.gate.is_none());
}

#[tokio::test]
async fn restart_after_merge_landed_just_closes_task() {
    // Проверка упала бы — значит, ворота не гоняются второй раз.
    let e = env_q(json!({ "checks": [{ "name": "упадёт", "command": "exit 1" }] }));
    let id = task_cut_at(&e, "merge", |_| {}).await;
    let branch = task(&e, &id).branch.unwrap();
    git(&e.repo, &["merge", "--no-ff", "-m", "Задача: влита до перезапуска", &branch]);
    engine::recover(&e.desk);
    gate_resume::resume(&e.desk, "mega", &id).await.unwrap();
    let done = wait_task(&e, &id, |t| t.status == "done").await;
    assert!(logged(&done, "check").is_empty(), "проверки не повторялись");
    assert!(logged(&done, "gate").iter().any(|l| l.contains("после слияния")));
}

#[tokio::test]
async fn foreign_half_merge_in_main_tree_is_left_alone() {
    let e = env_q(json!({}));
    let id = task_cut_at(&e, "merge", |_| {}).await;
    // Владелец сам вливает свою ветку — это не наше слияние.
    git(&e.repo, &["checkout", "-q", "-b", "own"]);
    std::fs::write(e.repo.join("own.txt"), "own\n").unwrap();
    git(&e.repo, &["add", "."]);
    git(&e.repo, &["commit", "-q", "-m", "own"]);
    git(&e.repo, &["checkout", "-q", "main"]);
    git(&e.repo, &["merge", "--no-ff", "--no-commit", "own"]);
    engine::recover(&e.desk);
    assert!(e.repo.join(".git/MERGE_HEAD").exists(), "чужое слияние не тронуто");
    assert!(task(&e, &id).blocked_reason.unwrap().contains("чужое"));
}

// ---------- 4. нестабильные проверки ----------

#[tokio::test]
async fn check_failing_once_then_passing_is_flaky_and_merges() {
    let tmp = tempfile::tempdir().unwrap();
    let mark = tmp.path().join("ran");
    let cmd = format!("test -f {m} && exit 0; touch {m}; echo первый раз; exit 1", m = mark.display());
    let e = env_q(json!({ "checks": [{ "name": "тесты", "command": cmd }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("нестабильная")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    let done = wait_task(&e, &t.id, |t| t.status == "done").await;
    assert_eq!(done.returns, 0, "не возвращена");
    let fl = logged(&done, "check-flaky");
    assert!(fl.len() == 1 && fl[0].contains("тесты") && fl[0].contains("нестабильна"), "{fl:?}");
    let r = &done.quality.unwrap().checks[0];
    assert!(r.ok && r.flaky);
    let stats = flaky::of_project(&d, "mega");
    assert_eq!(stats["тесты"].count, 1);
    assert_eq!(stats["тесты"].last_task, t.id);
    assert!(flaky::reset(&d, "mega", "тесты") && flaky::of_project(&d, "mega").is_empty());
}

#[tokio::test]
async fn check_failing_twice_returns_task() {
    let tmp = tempfile::tempdir().unwrap();
    let count = tmp.path().join("count");
    let cmd = format!("echo x >> {}; exit 2", count.display());
    let e = env_q(json!({ "checks": [{ "name": "сломана", "command": cmd }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("сломана")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    to_review_ready(&e, &t.id).await;
    let back = wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 2, "один перезапуск на том же коммите");
    assert!(logged(&back, "check-flaky").is_empty());
    assert!(flaky::of_project(&d, "mega").is_empty());
}

#[tokio::test]
async fn timeout_is_rerun_at_most_once_and_retries_can_be_off() {
    let tmp = tempfile::tempdir().unwrap();
    let count = tmp.path().join("count");
    let c = quality::Check { name: "медленная".into(), command: format!("echo x >> {}; sleep 5", count.display()), timeout: std::time::Duration::from_secs(1), ..Default::default() };
    let (r, failed) = quality::run_check_with_retries(tmp.path(), &c, &[], 3, |_, _| {}).await;
    assert!(!r.ok && r.timed_out && !r.flaky);
    assert_eq!(failed.len(), 1);
    assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 2, "таймаут — не больше одного перезапуска");
    // flakyRetries: 0 — без перезапуска.
    let c = quality::Check { name: "падает".into(), command: format!("echo y >> {}; exit 1", count.display()), timeout: std::time::Duration::from_secs(5), ..Default::default() };
    let (r, failed) = quality::run_check_with_retries(tmp.path(), &c, &[], 0, |_, _| {}).await;
    assert!(!r.ok && failed.is_empty());
    assert_eq!(std::fs::read_to_string(&count).unwrap().lines().filter(|l| *l == "y").count(), 1);
    assert_eq!(quality::QualityConfig::from_value(&json!({})).flaky_retries, 1, "по умолчанию — один перезапуск");
    assert_eq!(quality::QualityConfig::from_value(&json!({ "flakyRetries": 0 })).flaky_retries, 0);
}

// ---------- 6. вопросы владельцу пачками ----------

fn env_d(batch: u64) -> Env {
    let e = env_p(json!({ "decisions": { "batchSeconds": batch } }));
    // Автопуть не нужен: вопросы и ответы проверяются по одному.
    e
}

fn digests(e: &Env) -> Vec<crate::approvals::Approval> {
    e.desk.approvals.pending().into_iter().filter(|a| a.kind == ApprovalKind::Digest).collect()
}

fn permit_req(id: &str, task: &str, dangerous: bool, cmd: &str) -> ApprovalRequest {
    ApprovalRequest {
        request_id: id.into(),
        session_id: "s0".into(),
        project_id: "mega".into(),
        task_key: Some(format!("board:{task}")),
        session_title: "агент".into(),
        tool_name: "Bash".into(),
        what: format!("Bash: {cmd}"),
        url: "#/".into(),
        tag: "t".into(),
        model: None,
        dangerous,
        detail: cmd.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn batch_window_collects_questions_into_one_card_and_one_push() {
    let e = env_d(1);
    let d = e.desk.clone();
    let q = |t: Target, text: &str| Question::new("mega", "Mega", t, "вопрос", text);
    decisions::submit(&d, q(Target::Plan { item: 1 }, "Какой домен?"), false).unwrap();
    decisions::submit(&d, q(Target::Task { task: "t1".into() }, "Можно удалить старую миграцию?"), false).unwrap();
    decisions::submit(&d, q(Target::Permit { task: "t2".into(), session_id: "s0".into(), request_id: "r1".into() }, "Bash: make deploy-staging"), false).unwrap();
    // Тот же пункт второй раз — не второй вопрос.
    assert!(decisions::submit(&d, q(Target::Plan { item: 1 }, "Какой домен? (уточнил)"), false).is_none());
    settle().await;
    assert!(digests(&e).is_empty(), "окно ещё идёт");
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if !digests(&e).is_empty() {
            break;
        }
    }
    let ds = digests(&e);
    assert_eq!(ds.len(), 1, "одна карточка");
    assert_eq!(ds[0].tool_name, "Нужны решения (3)");
    assert!(ds[0].summary.contains("уточнил") && ds[0].summary.contains("deploy-staging"), "{}", ds[0].summary);
    assert_eq!(d.board.decisions.pushes.load(Ordering::SeqCst), 1, "один push на пачку");
    assert_eq!(crate::approvals::push_new_payload(&ds[0])["actions"][0]["action"], "open");
    assert_eq!(d.board.decisions.of_digest(&ds[0].id).len(), 3);
    // Срочное — сразу, мимо окна; неотвеченное из прежней карточки проекта переезжает в новую, прежняя закрывается.
    let first = ds[0].id.clone();
    decisions::submit(&d, q(Target::Task { task: "t3".into() }, "бюджет исчерпан — остановлена"), true).unwrap();
    for _ in 0..20 {
        settle().await;
    }
    let ds = digests(&e);
    assert_eq!(ds.len(), 1, "у проекта одна карточка");
    assert_ne!(ds[0].id, first);
    assert_eq!(ds[0].tool_name, "Нужны решения (4)");
    assert_eq!(d.board.decisions.of_digest(&ds[0].id).len(), 4);
    assert!(d.board.decisions.of_digest(&first).is_empty());
    assert_eq!(d.approvals.get(&first).unwrap().state, crate::approvals::ApprovalState::Answered);
    assert_eq!(d.board.decisions.pushes.load(Ordering::SeqCst), 2);
    // Закрыть без ответа: вопрос никуда не уходит и тем же текстом больше не всплывает; разрешение так не закрыть.
    let qs = d.board.decisions.of_digest(&ds[0].id);
    let plan = qs.iter().find(|x| matches!(x.target, Target::Plan { .. })).unwrap();
    let permit = qs.iter().find(|x| matches!(x.target, Target::Permit { .. })).unwrap();
    assert!(decisions::dismiss(&d, &permit.id, "ui").is_err());
    decisions::dismiss(&d, &plan.id, "ui").unwrap();
    assert!(d.board.decisions.get(&plan.id).unwrap().answered.is_some());
    assert!(decisions::submit(&d, q(Target::Plan { item: 1 }, "Какой домен? (уточнил)"), false).is_none());
    assert!(decisions::submit(&d, q(Target::Plan { item: 1 }, "Какой домен для API?"), false).is_some());
}

#[tokio::test]
async fn dangerous_and_publishing_permits_bypass_the_batch() {
    let e = env_d(120);
    let d = e.desk.clone();
    assert!(!decisions::permit_escalated(&d, "t", &permit_req("r1", "t", true, "rm -rf /"), "Mega"), "опасное — сразу");
    assert!(!decisions::permit_escalated(&d, "t", &permit_req("r2", "t", false, "git push origin main"), "Mega"), "публикация — сразу");
    let ask = ApprovalRequest { tool_name: "AskUserQuestion".into(), ..permit_req("r5", "t", false, "{}") };
    assert!(!decisions::permit_escalated(&d, "t", &ask, "Mega"), "вопрос агента — своей карточкой");
    assert!(decisions::permit_escalated(&d, "t", &permit_req("r3", "t", false, "make lint"), "Mega"), "обычное — в пачку");
    assert_eq!(d.board.decisions.open().len(), 1);
    // Окно 0 — без пачек: разрешение идёт как раньше.
    let e0 = env_d(0);
    assert!(!decisions::permit_escalated(&e0.desk, "t", &permit_req("r4", "t", false, "make lint"), "Mega"));
}

#[tokio::test]
async fn answers_route_to_plan_item_agent_and_permit() {
    let e = env_d(120);
    let d = e.desk.clone();
    // Пункт плана куратора ждёт владельца.
    d.board.memory.update("mega", &Agent::Curator, |m| {
        m.plan.steps.push(Step { id: 1, text: "Выбрать домен".into(), status: "waiting".into(), waiting_for: Some("owner".into()), question: Some("Какой домен?".into()), ..Default::default() });
        m.plan.next_id = 2;
    });
    decisions::sync_plan(&d, "mega");
    // Агент задачи ждёт владельца.
    let t = engine::create_task(&d, "mega", new_task("агент")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let agent_sid = sid(&e, &t.id);
    engine::move_task(&d, "mega", &t.id, "escalate_to_user", false).await.unwrap();
    // Разрешение, которое куратор отдал владельцу.
    d.board.permits.lock().unwrap().insert(
        "r9".into(),
        super::permits::Pending { project: "mega".into(), task: t.id.clone(), request: permit_req("r9", &t.id, false, "make lint"), project_name: "Mega".into(), since: std::time::Instant::now() },
    );
    super::permits::answer(&d, "mega", &t.id, "r9", "escalate", "не уверен", None).await.unwrap();
    assert!(d.approvals.pending().iter().all(|a| a.kind != ApprovalKind::Tool), "отдельной карточки разрешения нет — оно в пачке");
    let card = decisions::flush(&d, "mega", None).await.expect("карточка");
    assert_eq!(card.tool_name, "Нужны решения (3)");
    let qs = d.board.decisions.of_digest(&card.id);
    let find = |f: fn(&Target) -> bool| qs.iter().find(|q| f(&q.target)).unwrap().id.clone();
    let (qp, qt, qr) = (find(|t| matches!(t, Target::Plan { .. })), find(|t| matches!(t, Target::Task { .. })), find(|t| matches!(t, Target::Permit { .. })));

    let r = decisions::answer(&d, &qp, "example.org", None, "phone").await.unwrap();
    assert_eq!(r["routed"], "plan");
    let step = d.board.memory.get("mega", &Agent::Curator).plan.steps[0].clone();
    assert_eq!((step.answer.as_deref(), step.status.as_str()), (Some("example.org"), "todo"), "ответ — в пункт плана");
    assert!(e.fake.sent.lock().unwrap().iter().any(|(_, m)| m.contains("ответ владельца на вопрос по пункту [1]") && m.contains("example.org")));
    // Второй ответ на тот же вопрос — «уже отвечено».
    assert_eq!(decisions::answer(&d, &qp, "другое", None, "ui").await.unwrap()["already"], true);

    let r = decisions::answer(&d, &qt, "Да, удаляй", None, "phone").await.unwrap();
    assert_eq!(r["routed"], "task");
    assert!(e.fake.sent_to(&agent_sid).iter().any(|m| m.ends_with("Да, удаляй")), "ответ — сообщением агенту: {:?}", e.fake.sent_to(&agent_sid));
    assert_eq!(d.approvals.get(&card.id).unwrap().state, ApprovalState::Pending, "ещё один вопрос ждёт");

    assert!(decisions::answer(&d, &qr, "", None, "phone").await.is_err(), "разрешению нужно allow или deny");
    let r = decisions::answer(&d, &qr, "", Some("allow"), "phone").await.unwrap();
    assert_eq!(r["routed"], "permit");
    let answers = e.fake.answers.lock().unwrap().clone();
    assert!(answers.iter().any(|(s, id, a)| s == "s0" && id == "r9" && matches!(a, PermissionAnswer::Allow { .. })), "решение — в CLI агента");
    let card = d.approvals.get(&card.id).unwrap();
    assert_eq!((card.state, card.by.as_deref()), (ApprovalState::Answered, Some("phone")), "все отвечены — карточка закрыта");
}

#[tokio::test]
async fn question_answered_elsewhere_leaves_the_card() {
    let e = env_d(120);
    let d = e.desk.clone();
    decisions::permit_escalated(&d, "t", &permit_req("r5", "t", false, "make lint"), "Mega");
    let card = decisions::flush(&d, "mega", None).await.unwrap();
    // Владелец ответил в чате задачи: карточка запроса закрылась — вопрос из пачки тоже.
    super::permits::forget(&d, "r5");
    assert!(d.board.decisions.open().is_empty());
    assert_eq!(d.approvals.get(&card.id).unwrap().state, ApprovalState::Answered);
}

/// Перезапуск панели: новый `Desk` на тех же данных (доска, план куратора, `decisions.json`), как при старте
/// (`server.rs`: `recover`, затем `restore_after_restart`).
async fn restart(e: &Env, after_restart: bool) -> (std::sync::Arc<crate::Desk>, std::sync::Arc<super::tests::Fake>) {
    for _ in 0..3 {
        settle().await;
    }
    assert!(e.desk.board.flush(std::time::Duration::from_secs(5)), "доска записана");
    let mut cfg = (*e.desk.config()).clone();
    cfg.resume.after_restart = after_restart;
    let d = crate::Desk::new(e.desk.paths.clone(), cfg, e.desk.env.clone());
    let fake = std::sync::Arc::new(super::tests::Fake::default());
    d.set_claude(fake.clone());
    engine::recover(&d);
    decisions::restore_after_restart(&d).await;
    (d, fake)
}

#[tokio::test]
async fn owner_questions_survive_restart_dismissed_and_stale_do_not() {
    let e = env_d(120);
    let d = e.desk.clone();
    d.board.memory.update("mega", &Agent::Curator, |m| {
        for (id, q) in [(1, "Какой домен?"), (2, "Какой цвет кнопки?"), (3, "Уже не важно?")] {
            m.plan.steps.push(Step { id, text: format!("Пункт {id}"), status: "waiting".into(), waiting_for: Some("owner".into()), question: Some(q.into()), ..Default::default() });
        }
        m.plan.next_id = 4;
    });
    decisions::sync_plan(&d, "mega");
    // Четыре задачи у владельца: первая стоит на запросе разрешения (процесс CLI умрёт с панелью),
    // вторая ждёт ответа, третья потом ушла в Done, четвёртую владелец закроет без ответа.
    let mut ids = Vec::new();
    for n in 1..=4 {
        let t = engine::create_task(&d, "mega", new_task(&format!("задача {n}"))).await.unwrap();
        engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
        ids.push(t.id);
    }
    settle().await;
    for id in &ids[1..] {
        engine::move_task(&d, "mega", id, "escalate_to_user", false).await.unwrap();
    }
    d.board.update_task("mega", &ids[0], |t| {
        t.phase_status = Some("blocked".into());
        t.blocked_reason = Some(format!("{}Bash: make lint", super::permits::WAIT_CURATOR));
    })
    .unwrap();
    d.board.update_task("mega", &ids[2], |t| t.status = "done".into()).unwrap();
    let card = decisions::flush(&d, "mega", None).await.unwrap();
    let qs = d.board.decisions.of_digest(&card.id);
    let id_of = |key: &str| qs.iter().find(|q| q.key() == key).unwrap().id.clone();
    decisions::dismiss(&d, &id_of("plan:mega:2"), "ui").unwrap();
    decisions::dismiss(&d, &id_of(&format!("task:mega:{}", ids[3])), "ui").unwrap();
    // Пункт 3 больше не ждёт владельца.
    d.board.memory.update("mega", &Agent::Curator, |m| m.plan.steps[2].status = "done".into());

    let (d2, fake2) = restart(&e, true).await;
    let mut open: Vec<String> = d2.board.decisions.open().iter().map(|q| q.key()).collect();
    open.sort();
    assert_eq!(open, vec!["plan:mega:1".to_string(), format!("task:mega:{}", ids[1])], "ждёт владельца сейчас — и только это");
    let cards: Vec<_> = d2.approvals.pending().into_iter().filter(|a| a.kind == ApprovalKind::Digest).collect();
    assert_eq!(cards.len(), 1, "одна карточка на проект");
    assert_eq!(cards[0].tool_name, "Нужны решения (2)");
    assert_eq!(d2.board.decisions.pushes.load(Ordering::SeqCst), 0, "о вопросах уже уведомляли — без push");
    // Задача на разрешении: ход прерван перезапуском — продолжение поднимет агента, он спросит снова.
    let tp = d2.board.task("mega", &ids[0]).unwrap();
    assert_eq!(tp.phase_status.as_deref(), Some("exited"));
    assert!(tp.blocked_reason.as_deref().unwrap().starts_with(engine::RESTART_PERMIT_REASON), "{:?}", tp.blocked_reason);
    let acts = crate::resume::plan(&d2, None, chrono::Utc::now());
    assert!(acts.contains(&crate::resume::Action::Task { project: "mega".into(), task: ids[0].clone() }), "{acts:?}");
    // Ответы — туда же, куда до перезапуска.
    let q_of = |key: &str| d2.board.decisions.open().into_iter().find(|q| q.key() == key).unwrap().id;
    let r = decisions::answer(&d2, &q_of("plan:mega:1"), "example.org", None, "ui").await.unwrap();
    assert_eq!(r["routed"], "plan");
    assert_eq!(d2.board.memory.get("mega", &Agent::Curator).plan.steps[0].answer.as_deref(), Some("example.org"));
    let r = decisions::answer(&d2, &q_of(&format!("task:mega:{}", ids[1])), "Да, удаляй", None, "ui").await.unwrap();
    assert_eq!(r["routed"], "task");
    assert!(fake2.sent.lock().unwrap().iter().any(|(_, m)| m.ends_with("Да, удаляй")), "ответ — агенту задачи");

    // Ещё перезапуск, продолжение выключено: закрытое без ответа и отвеченное не всплывают,
    // а задача на разрешении — пунктом, ответ на который её продолжит.
    let (d3, fake3) = restart(&e, false).await;
    let open = d3.board.decisions.open();
    let keys: Vec<String> = open.iter().map(|q| q.key()).collect();
    assert_eq!(keys, vec![format!("task:mega:{}", ids[0])], "отвеченное (пункт 1, задача 2) не всплывает");
    let qp = open.iter().find(|q| q.key() == format!("task:mega:{}", ids[0])).unwrap();
    assert!(qp.text.contains("запросе разрешения") && qp.text.contains("make lint"), "{}", qp.text);
    let r = decisions::answer(&d3, &qp.id, "продолжай", None, "ui").await.unwrap();
    assert_eq!(r["routed"], "task");
    assert!(fake3.sent.lock().unwrap().iter().any(|(_, m)| m.ends_with("продолжай")));
}

// ---------- карточки правил на телефоне ----------

#[tokio::test]
async fn rule_card_push_payload_and_phone_actions() {
    let e = env_d(120);
    let d = e.desk.clone();
    let req = ApprovalRequest { request_id: "rule-x".into(), project_id: "mega".into(), tool_name: "Разрешать всегда".into(), what: "Bash(cargo test:*)".into(), detail: "Bash(cargo test:*)".into(), ..permit_req("rule-x", "t", false, "") };
    let mut a = crate::approvals::Approval::from_request(&req, "Mega".into());
    a.kind = ApprovalKind::Rule;
    let a = d.approvals.add(a).unwrap();
    let p = crate::approvals::push_new_payload(&a);
    assert_eq!(p["type"], "approval");
    assert_eq!(p["kind"], "rule");
    assert_eq!(p["actions"], json!([{ "action": "allow", "title": "Разрешать всегда" }, { "action": "deny", "title": "Не предлагать" }]));
    assert!(p["title"].as_str().unwrap().contains("разрешать всегда Bash(cargo test:*)"));
    // «Не предлагать» с телефона — то же, что кнопка в панели.
    let r = super::permit_learn::decide(&d, "rule-x", false, "phone").unwrap();
    assert!(!r.already);
    let a = d.approvals.get("rule-x").unwrap();
    assert_eq!((a.state, a.by.as_deref()), (ApprovalState::Denied, Some("phone")));
    let closed = crate::approvals::push_resolved_payload(&a);
    assert_eq!(closed["tag"], "approval-rule-x");
}

// ---------- правила из чата ----------

#[tokio::test]
async fn chat_rules_are_listed_and_removable() {
    let e = env_d(120);
    let d = e.desk.clone();
    std::fs::write(d.paths.data_dir.join("permissions.json"), json!({ "mega": { "bash": ["git status", "cargo test"], "tools": ["Edit"] } }).to_string()).unwrap();
    let v = super::permit_library::view(&d, "mega").unwrap();
    assert_eq!(v["chatRules"], json!({ "bash": ["git status", "cargo test"], "tools": ["Edit"] }));
    assert!(super::permit_library::forget_chat_rule(&d, "mega", "bash", "git status").unwrap());
    assert!(super::permit_library::forget_chat_rule(&d, "mega", "tools", "Edit").unwrap());
    assert!(!super::permit_library::forget_chat_rule(&d, "mega", "bash", "нет такого").unwrap());
    assert!(super::permit_library::forget_chat_rule(&d, "mega", "что-то", "x").is_err());
    let v = super::permit_library::view(&d, "mega").unwrap();
    assert_eq!(v["chatRules"], json!({ "bash": ["cargo test"], "tools": [] }));
}

#[tokio::test]
async fn chat_rules_go_through_the_session_manager() {
    let e = env_d(120);
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("permissions.json"), json!({ "p": { "bash": ["ls"], "tools": [] } }).to_string()).unwrap();
    let b = crate::claude_backend::DeskClaudeBackend::new(tmp.path().to_path_buf(), e.desk.host(), Default::default());
    assert_eq!(b.chat_rules("p").unwrap().bash, vec!["ls".to_string()]);
    assert!(b.forget_chat_rule("p", desk_claude::rules::RuleKind::Bash, "ls"));
    assert!(b.chat_rules("p").unwrap().bash.is_empty(), "менеджер сразу не пропускает правило");
    let file = std::fs::read_to_string(tmp.path().join("permissions.json")).unwrap();
    assert!(!file.contains("\"ls\""), "и в файле его нет: {file}");
}

// ---------- слияние куратором переживает обрыв запроса ----------

/// Ворота качества на долгой проверке, задача в Review и ждёт слияния куратором.
async fn merge_ready(check: &str) -> (Env, String) {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "notifyDone": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let p = json!({ "id": "mega", "name": "Mega", "quality": { "checks": [{ "name": "долгая", "command": check }] } });
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("слияние")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    commit_in_worktree(&e, &t.id, "b.txt", "b\n");
    d.board.update_task("mega", &t.id, |t| t.status = "review".into()).unwrap();
    (e, t.id)
}

#[cfg(unix)]
#[tokio::test]
async fn curator_merge_survives_dropped_request() {
    let (e, id) = merge_ready("sleep 1").await;
    // MCP-клиент бросил запрос посреди проверок (как по своему таймауту).
    let call = super::actions::move_task(&e.desk, "mega", &id, "done_and_merge", None, false, super::actions::Who::Curator);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(300), call).await.is_err(), "ворота идут дольше");
    let done = wait_task(&e, &id, |t| logged(t, "note").iter().any(|n| n.contains("ворота пройдены, влита"))).await;
    assert_eq!(done.status, "done");
    assert!(e.repo.join("b.txt").exists(), "влита");
}

#[cfg(unix)]
#[tokio::test]
async fn curator_merge_answers_pending_then_notes_result() {
    let (e, id) = merge_ready("sleep 1").await;
    let r = super::actions::merge_detached(&e.desk, "mega", &id, false, Some(std::time::Duration::from_millis(200))).await.unwrap();
    assert_eq!(r["pending"], true, "{r}");
    let done = wait_task(&e, &id, |t| logged(t, "note").iter().any(|n| n.contains("ворота пройдены, влита"))).await;
    assert_eq!(done.status, "done");
    // Успели — итог в ответе, без лишней заметки.
    let (e, id) = merge_ready("true").await;
    let r = super::actions::merge_detached(&e.desk, "mega", &id, false, Some(std::time::Duration::from_secs(30))).await.unwrap();
    assert_eq!((r["ok"].as_bool(), r["merged"].as_bool()), (Some(true), Some(true)), "{r}");
    assert!(!logged(&task(&e, &id), "note").iter().any(|n| n.contains("ворота пройдены")));
}

#[cfg(unix)]
#[tokio::test]
async fn task_launch_survives_dropped_request() {
    let e = env_board("launch", 3, json!({}), json!({}), json!({ "notifyDone": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    // Подготовка worktree дольше, чем клиент ждёт ответа (как прогрев при нехватке места).
    let p = json!({ "id": "mega", "name": "Mega", "prepareCommands": ["sleep 1"] });
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("запуск")).await.unwrap();
    // MCP-клиент бросил запрос посреди подготовки worktree.
    let call = engine::move_task(&d, "mega", &t.id, "move_to_planning", true);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(300), call).await.is_err(), "подготовка идёт дольше");
    let started = wait_task(&e, &t.id, |t| t.session_id.is_some()).await;
    assert_eq!(started.status, "planning");
    assert!(started.worktree.is_some(), "worktree записан");
}
