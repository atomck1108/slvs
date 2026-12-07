//! Возвраты → уроки (с источником, без повторов, с весом) и точность независимого ревью на
//! синтетических историях задач.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::*;
use crate::board::brief;
use crate::board::quality::ReviewResult;
use crate::board::tests::{env_board, env_with, new_task, settle, Env};
use crate::board::{engine, mcp, Caller, Role};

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

async fn wait_task(e: &Env, id: &str, ok: impl Fn(&Task) -> bool) -> Task {
    for _ in 0..150 {
        settle().await;
        let t = task(e, id);
        if ok(&t) {
            return t;
        }
    }
    panic!("задача не дошла: {:?}", task(e, id).status);
}

fn commit_in_worktree(e: &Env, id: &str, file: &str, text: &str) {
    let wt = PathBuf::from(task(e, id).worktree.unwrap());
    std::fs::write(wt.join(file), text).unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "работа"]);
}

async fn to_review_ready(e: &Env, id: &str) {
    let s = task(e, id).session_id.unwrap();
    e.fake.finish_turn(&s, "сделал");
    wait_task(e, id, |t| t.status == "review").await;
    e.fake.finish_turn(&s, "Проверено.\nИТОГ: готово");
}

async fn wait_lessons(e: &Env, n: usize) -> Vec<brief::Lesson> {
    for _ in 0..100 {
        settle().await;
        let b = brief::load(&e.desk, "mega");
        if b.lessons.len() >= n {
            return b.lessons;
        }
    }
    panic!("уроков нет: {:?}", brief::load(&e.desk, "mega").lessons);
}

const CHECK: &str = "test -f ok.txt || { echo 'error: нет ok.txt в корне'; exit 3; }";

/// Возврат по проверке, агент передал урок в отчёте — урок с источником, при слиянии второго нет.
#[tokio::test]
async fn lesson_from_agent_after_return_has_source() {
    let e = env_q(json!({ "checks": [{ "name": "ok-файл", "command": CHECK }] }));
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("урок агента")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    to_review_ready(&e, &t.id).await;
    wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
    let msg = e.fake.sent_to(&task(&e, &t.id).session_id.unwrap()).last().cloned().unwrap();
    assert!(msg.contains("передай lessons") && msg.contains("об этом возврате"), "просьба об уроке: {msg}");
    assert_eq!(load(&d, "mega").pending[&t.id].len(), 1);

    let me = Caller { project: "mega".into(), role: Role::Task(t.id.clone()), chat: None };
    mcp::call(&d, &me, "report", &json!({ "text": "починил", "lessons": ["ok.txt должен лежать в корне репозитория"] })).await.unwrap();
    let l = wait_lessons(&e, 1).await;
    let num = task(&e, &t.id).number;
    assert_eq!(l[0].source.as_deref(), Some(format!("#{num} · проверка не прошла").as_str()));
    assert!(load(&d, "mega").pending[&t.id][0].lesson);

    commit_in_worktree(&e, &t.id, "ok.txt", "ok\n");
    to_review_ready(&e, &t.id).await;
    wait_task(&e, &t.id, |t| t.status == "done").await;
    for _ in 0..10 {
        settle().await;
    }
    assert!(!load(&d, "mega").pending.contains_key(&t.id), "возвраты разобраны");
    assert_eq!(brief::load(&d, "mega").lessons.len(), 1, "урок агента уже есть — своего панель не пишет");
}

/// Агент урока не дал — при слиянии панель пишет его сама (без дешёвой модели — по имени проверки и
/// строке ошибки); тот же провал в другой задаче — тот же урок с весом 2, а не второй.
#[tokio::test]
async fn fallback_lesson_on_merge_and_repeat_raises_weight() {
    let e = env_q(json!({ "checks": [{ "name": "ok-файл", "command": CHECK }] }));
    let d = e.desk.clone();
    for (i, file) in ["a.txt", "b.txt"].iter().enumerate() {
        let t = engine::create_task(&d, "mega", new_task(&format!("без урока {i}"))).await.unwrap();
        engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
        settle().await;
        commit_in_worktree(&e, &t.id, file, "x\n");
        if i == 1 {
            // Первая задача влила ok.txt — во второй его убирают, и проверка падает так же.
            let wt = PathBuf::from(task(&e, &t.id).worktree.unwrap());
            git(&wt, &["rm", "-q", "ok.txt"]);
            git(&wt, &["commit", "-q", "-m", "убрал"]);
        }
        to_review_ready(&e, &t.id).await;
        wait_task(&e, &t.id, |t| t.returns == 1 && t.status == "running").await;
        commit_in_worktree(&e, &t.id, "ok.txt", "ok\n");
        to_review_ready(&e, &t.id).await;
        wait_task(&e, &t.id, |t| t.status == "done").await;
        let l = wait_lessons(&e, 1).await;
        assert_eq!(l.len(), 1, "{l:?}");
        let x = &l[0];
        assert!(x.text.contains("«ok-файл»") && x.text.contains("error: нет ok.txt") && x.text.contains("ok.txt"), "{x:?}");
        assert!(x.source.as_deref().unwrap().ends_with("проверка не прошла"));
        if i == 1 {
            for _ in 0..20 {
                settle().await;
                if brief::load(&d, "mega").lessons[0].weight() == 2 {
                    break;
                }
            }
            assert_eq!(brief::load(&d, "mega").lessons[0].weight(), 2, "повтор — вес, а не второй урок");
            assert!(brief::render(&brief::load(&d, "mega"), true).contains("repeated 2 times"));
        }
    }
}

#[test]
fn fallback_text_per_kind_and_error_line() {
    assert_eq!(error_line("Compiling…\nerror[E0425]: нет имени `x`\n  --> src/a.rs:3\n[таймаут]"), "error[E0425]: нет имени `x`");
    assert_eq!(error_line("всё ок\nпоследняя"), "последняя");
    let p = |kind: &str, why: &str, detail: &str| PendingReturn { kind: kind.into(), why: why.into(), detail: detail.into(), ..PendingReturn::default() };
    let l = fallback_lesson(&p(RET_CHECK, "проверка «тесты» не прошла", "«тесты»: FAILED a::b"), &["src/a.rs".into()]);
    assert_eq!(l, "Проверка «тесты»: FAILED a::b — прогоняй её до Review. Исправлено в src/a.rs.");
    assert!(fallback_lesson(&p(RET_REVIEW, "ревью", "нет теста на парсер."), &[]).starts_with("Независимое ревью отклоняло: нет теста на парсер."));
    assert!(fallback_lesson(&p(RET_MERGE, "конфликт с main: a.txt", ""), &[]).contains("вливай базу"));
    let many: Vec<String> = (0..5).map(|i| format!("f{i}.rs")).collect();
    assert!(fallback_lesson(&p(RET_SELF_REVIEW, "ревью: не готово — нет доков", ""), &many).contains("в 5 файлах (f0.rs, f1.rs, …)"));
}

#[test]
fn lessons_dedupe_and_weight_survive_cap() {
    let mut v = Vec::new();
    brief::merge_lessons(&mut v, Some("t1"), Some("#1 · проверка не прошла"), &["Тесты web идут только через yarn test".into()]);
    brief::merge_lessons(&mut v, Some("t2"), None, &["тесты web идут только через yarn test в workspaCE".into()]);
    assert_eq!(v.len(), 1);
    assert_eq!((v[0].weight(), v[0].source.as_deref(), v[0].task.as_deref()), (2, Some("#1 · проверка не прошла"), Some("t2")), "вес растёт, источник остаётся");
    for i in 0..brief::LESSONS_CAP + 5 {
        brief::merge_lessons(&mut v, None, None, &[format!("одиночный урок{i} про модуль{i}")]);
    }
    assert_eq!(v.len(), brief::LESSONS_CAP);
    assert!(v.iter().any(|l| l.text.contains("yarn test")), "тяжёлый не вытеснен");
    assert!(!v.iter().any(|l| l.text.contains("урок0 ")) && v.iter().any(|l| l.text.contains(&format!("урок{} ", brief::LESSONS_CAP + 4))), "из лёгких уходят старые");
}

// ---------- точность ревью ----------

#[test]
fn paths_and_classification() {
    assert_eq!(problem_paths("src/board/qa.rs:42 — нет проверки; `web/App.tsx` тоже"), vec!["src/board/qa.rs", "web/App.tsx"]);
    assert_eq!(problem_paths("в файле parser.py нет теста, см. https://x.io/a"), vec!["parser.py"]);
    assert!(problem_paths("нет теста на граничный случай, версия 1.2").is_empty());
    let pr = |s: &str| vec![s.to_string()];
    assert_eq!(classify(&pr("src/a.rs:10 паника"), 1, &["crates/x/src/a.rs".into()]).0, OUT_VALID);
    assert_eq!(classify(&pr("src/a.rs:10 паника"), 1, &["src/b.rs".into()]).0, OUT_FALSE, "правки мимо");
    assert_eq!(classify(&pr("нет теста"), 2, &["tests/t.rs".into()]).0, OUT_VALID, "без путей — любая правка агента");
    assert_eq!(classify(&pr("src/a.rs плохо"), 0, &[]).0, OUT_FALSE, "спорил, не правил");
}

#[test]
fn precision_per_model_and_hint() {
    let rec = |model: &str, outcome: &str, miss: Option<&str>| ReviewRec { t: 1, model: model.into(), outcome: outcome.into(), miss: miss.map(String::from), ..ReviewRec::default() };
    let mut v = vec![rec("opus", OUT_VALID, None), rec("opus", OUT_VALID, None), rec("opus", OUT_VALID, None), rec("opus", OUT_FALSE, None), rec("haiku", OUT_FALSE, None), rec("haiku", OUT_PENDING, None)];
    v.extend((0..4).map(|_| rec("haiku", OUT_PASS, None)));
    v.push(rec("haiku", OUT_PASS, Some(MISS_CHECK)));
    let (p, models) = precision(&v, 0);
    assert_eq!((p.reviews, p.rejections, p.valid, p.false_alarms, p.pending, p.misses, p.passes), (11, 6, 3, 2, 1, 1, 5));
    assert_eq!(p.valid_rate, Some(0.6));
    let opus = models.iter().find(|m| m.key == "opus").unwrap();
    assert_eq!((opus.valid_rate, opus.false_rate), (Some(0.75), Some(0.25)));
    let haiku = models.iter().find(|m| m.key == "haiku").unwrap();
    assert_eq!((haiku.valid_rate, haiku.misses), (Some(0.0), 1));
    assert_eq!(hint(&p).as_deref(), Some("ревью находит реальные проблемы в 60% отказов — можно включить «для крупных правок»"));
    assert!(hint(&precision(&v[..5], 0).0).is_none(), "меньше 10 ревью — без совета");
    assert!(precision(&v, 2).0.reviews == 0, "срок");
}

/// Синтетические истории: ветка задачи в настоящем git, ревью и слияния вызываются напрямую.
#[tokio::test]
async fn review_histories_classified() {
    let e = env_with("merge", 3);
    let d = &e.desk;
    let repo = e.repo.clone();
    let mk = |e: &Env, title: &str| {
        let title = title.to_string();
        let d = e.desk.clone();
        let repo = e.repo.clone();
        async move {
            let t = engine::create_task(&d, "mega", new_task(&title)).await.unwrap();
            let br = format!("b-{}", t.number);
            git(&repo, &["branch", &br, "main"]);
            d.board
                .update_task("mega", &t.id, |x| {
                    x.repo = Some(repo.to_string_lossy().into_owned());
                    x.branch = Some(br.clone());
                    x.base_branch = Some("main".into());
                    x.clone()
                })
                .unwrap()
        }
    };
    let on_branch = |br: &str, file: &str, text: &str| {
        git(&repo, &["checkout", "-q", br]);
        std::fs::create_dir_all(repo.join(file).parent().unwrap()).unwrap();
        std::fs::write(repo.join(file), text).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", &format!("правка {file}")]);
        git(&repo, &["checkout", "-q", "main"]);
    };
    let reject = |p: &str| ReviewResult { ok: false, severity: "major".into(), problems: vec![p.into()], model: Some("rev-a".into()), note: None };
    let pass = ReviewResult { ok: true, severity: "none".into(), problems: vec![], model: Some("rev-a".into()), note: None };

    // 1. Отказ по делу: агент поправил файл из замечания, следующее ревью прошло.
    let t1 = mk(&e, "по делу").await;
    on_branch(t1.branch.as_deref().unwrap(), "src/a.rs", "1\n");
    on_review(d, "mega", &t1, &reject("src/a.rs:1 нет обработки ошибки")).await;
    on_branch(t1.branch.as_deref().unwrap(), "src/a.rs", "2\n");
    on_review(d, "mega", &t1, &pass).await;
    // 2. Ложная тревога: агент спорил, правок нет — влили поверх отказа.
    let t2 = mk(&e, "ложная").await;
    on_branch(t2.branch.as_deref().unwrap(), "src/b.rs", "1\n");
    on_review(d, "mega", &t2, &reject("src/b.rs: лишний код")).await;
    finish(d, "mega", &t2, true).await;
    // 3. Правки мимо замечаний — тоже ложная тревога.
    let t3 = mk(&e, "мимо").await;
    on_review(d, "mega", &t3, &reject("web/App.tsx падает на пустом списке")).await;
    on_branch(t3.branch.as_deref().unwrap(), "docs/x.md", "x\n");
    on_review(d, "mega", &t3, &pass).await;
    // 4. Ревью прошло, потом упала проверка — пропуск.
    let t4 = mk(&e, "пропуск проверки").await;
    on_review(d, "mega", &t4, &pass).await;
    let hint = on_return(d, "mega", &t4.id, RET_CHECK, "проверка «тесты» не прошла").await;
    assert!(hint.contains("lessons"));
    // 5. Ревью прошло, влили, владелец откатил слияние.
    let t5 = mk(&e, "откат").await;
    on_branch(t5.branch.as_deref().unwrap(), "src/e.rs", "e\n");
    on_review(d, "mega", &t5, &pass).await;
    git(&repo, &["merge", "--no-ff", "-q", "-m", &format!("Задача {}: откат", t5.id), t5.branch.as_deref().unwrap()]);
    finish(d, "mega", &t5, true).await;
    let merge = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["revert", "--no-edit", "-m", "1", &merge]);
    scan_reverts(d, "mega", true).await;
    // 6. Ревью не состоялось — не считается.
    on_review(d, "mega", &t5, &ReviewResult { note: Some("таймаут".into()), ..pass.clone() }).await;

    let f = load(d, "mega");
    let by = |id: &str| f.reviews.iter().filter(|r| r.task == id).map(|r| (r.outcome.as_str(), r.miss.as_deref())).collect::<Vec<_>>();
    assert_eq!(by(&t1.id), vec![(OUT_VALID, None), (OUT_PASS, None)]);
    assert_eq!(by(&t2.id), vec![(OUT_FALSE, None)]);
    assert!(f.reviews.iter().find(|r| r.task == t2.id).unwrap().note.contains("влили поверх"));
    assert_eq!(by(&t3.id), vec![(OUT_FALSE, None), (OUT_PASS, None)]);
    assert_eq!(by(&t4.id), vec![(OUT_PASS, Some(MISS_CHECK))]);
    assert_eq!(by(&t5.id), vec![(OUT_PASS, Some(MISS_REVERT))]);
    assert_eq!(f.reviews.iter().find(|r| r.task == t5.id).unwrap().merge.as_deref(), Some(merge.as_str()));
    let (p, models) = precision(&f.reviews, 0);
    assert_eq!((p.reviews, p.rejections, p.valid, p.false_alarms, p.misses), (7, 3, 1, 2, 2));
    assert_eq!(models.len(), 1);
}
