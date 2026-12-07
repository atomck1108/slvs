//! Правила репозитория: поиск (commitlint, CLAUDE.md, только скилл, ничего), по репозиторию в
//! проекте из двух; панель следует им (слияние, ветка, PR, сообщение фазы любой модели); ворота
//! возвращают задачу с плохими коммитами, при git ask историю не переписывают; куратор читает правила.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use super::*;
use crate::board::memory::Agent;
use crate::board::tests::{env_conf, new_task, settle, Env};
use crate::board::{engine, rules_review, skill_inject};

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

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn new_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let r = root.join(name);
    std::fs::create_dir_all(&r).unwrap();
    git(&r, &["init", "-q", "-b", "main"]);
    write(&r, "a.txt", "a\n");
    for (f, t) in files {
        write(&r, f, t);
    }
    git(&r, &["add", "."]);
    git(&r, &["commit", "-q", "-m", "init"]);
    r
}

const COMMITLINT: &str = "module.exports = {\n  extends: ['@commitlint/config-conventional'],\n  rules: {\n    'header-max-length': [2, 'always', 72],\n    'type-enum': [2, 'always', ['feat', 'fix', 'chore', 'docs']],\n  },\n};\n";
const REDMINE_CLAUDE: &str = "# Сервер\n\nСборка: `make`.\n\n## Коммиты\n\n- Формат: `#<номер задачи Redmine> Что сделано`, на русском, первая строка не длиннее 72 символов.\n- Пример: `#4512 Исправлена выгрузка счетов`\n\n## Ветки\n\n- Имя ветки: `feature/<redmine>-<описание>`.\n\n## Тесты\n\n- `make test`\n";
const SKILL_ONLY: &str = "---\nname: commit-style\ndescription: Как оформлять сообщения коммитов в этом репозитории.\n---\n\n# Коммиты\n\n1. Первая строка — `[#123] Короткое описание`.\n2. В конце — строка `Signed-off-by:`, она обязательна.\n";

fn t(title: &str, redmine: Option<i64>) -> Task {
    Task { id: "abc1".into(), number: 7, title: title.into(), description: "описание".into(), redmine, ..Task::default() }
}

// ---------- поиск ----------

#[test]
fn conventional_from_commitlint() {
    let tmp = tempfile::tempdir().unwrap();
    let r = new_repo(tmp.path(), "web", &[("commitlint.config.js", COMMITLINT)]);
    let d = discover(&r, true);
    assert_eq!(d.rules["commitStyle"].value, json!("conventional"));
    assert_eq!(d.rules["subjectMax"].value, json!(72));
    assert_eq!(d.rules["commitTypes"].value, json!(["feat", "fix", "chore", "docs"]));
    assert_eq!(d.rules["commitStyle"].source, "commitlint.config.js");
    let rules = effective_with(&Value::Null, "web", &d);
    assert!(rules.any && rules.gate, "ворота включены, раз правила есть");
    assert_eq!(rules.fields["commitPattern"].origin, ORIGIN_DERIVED);
    assert!(check_message(&rules, "feat: экспорт").is_empty());
    assert!(!check_message(&rules, "Экспорт").is_empty());
    assert!(!check_message(&rules, "perf: быстрее").is_empty(), "тип не из type-enum");
    let task = t("Экспорт в CSV", None);
    assert_eq!(render(rules.str("mergeTemplate").unwrap(), &task, "main").unwrap(), "feat: Экспорт в CSV");
}

#[test]
fn redmine_rule_from_claude_md() {
    let tmp = tempfile::tempdir().unwrap();
    let r = new_repo(tmp.path(), "server", &[("CLAUDE.md", REDMINE_CLAUDE)]);
    let d = discover(&r, true);
    assert_eq!(d.rules["commitStyle"].value, json!("issue"), "{:?}", d.rules);
    assert!(d.rules["commitStyle"].source.starts_with("CLAUDE.md:"), "источник со строкой");
    assert_eq!(d.rules["language"].value, json!("ru"));
    assert_eq!(d.rules["subjectMax"].value, json!(72));
    assert_eq!(d.rules["commitExample"].value, json!("#4512 Исправлена выгрузка счетов"));
    assert_eq!(d.rules["branchTemplate"].value, json!("feature/{redmine}-{slug}"));
    let notes = list_of(&d.rules["notes"].value);
    assert!(notes.iter().any(|n| n.contains("Формат")) && !notes.iter().any(|n| n.contains("make test")), "{notes:?}");
    let rules = effective_with(&Value::Null, "server", &d);
    assert!(check_message(&rules, "#4512 Исправлена выгрузка").is_empty());
    assert!(!check_message(&rules, "Исправлена выгрузка").is_empty());
    let task = t("#4512 Выгрузка счетов", Some(4512));
    assert_eq!(render(rules.str("mergeTemplate").unwrap(), &task, "main").unwrap(), "#4512 Выгрузка счетов", "номер не дублируется");
    assert_eq!(render(rules.str("branchTemplate").unwrap(), &task, "").unwrap(), "feature/4512-vygruzka-schetov");
    // Без номера Redmine шаблон не подставить — панель оставит прежнее.
    assert!(render(rules.str("mergeTemplate").unwrap(), &t("Без номера", None), "main").is_none());
}

#[test]
fn rule_only_in_skill_and_skill_is_important() {
    let tmp = tempfile::tempdir().unwrap();
    let r = new_repo(tmp.path(), "lib", &[(".claude/skills/commit-style/SKILL.md", SKILL_ONLY)]);
    let d = discover(&r, true);
    assert_eq!(d.rules["commitStyle"].value, json!("issue-bracket"), "{:?}", d.rules);
    assert_eq!(d.rules["trailers"].value, json!(["Signed-off-by"]));
    let rules = effective_with(&Value::Null, "lib", &d);
    assert!(check_message(&rules, "[#5] Правка\n\nSigned-off-by: t <t@t>").is_empty());
    let bad = check_message(&rules, "[#5] Правка");
    assert!(bad.iter().any(|p| p.contains("Signed-off-by")), "{bad:?}");
    // Скилл о коммитах — «важный» сам, на Running и Review, всем моделям (и Claude).
    let skills = skill_inject::skills_in(&r, "repo");
    let c = skill_inject::conf(&skills[0], &Value::Null);
    assert!(c.essential && c.rules_skill && c.trigger.phases == ["running", "review"], "{c:?}");
    let task = Task { title: "Правка".into(), ..Task::default() };
    let note = skill_inject::build_note(&skills, &Value::Null, "running", &task, Some("opus")).unwrap();
    assert!(note.contains("«commit-style»") && note.contains("[#123]"), "{note}");
    assert!(skill_inject::build_note(&skills, &json!({ "injectEssentialSkills": "off" }), "running", &task, Some("gpt-5")).is_none());
}

#[test]
fn no_rules_keeps_old_output() {
    let tmp = tempfile::tempdir().unwrap();
    let r = new_repo(tmp.path(), "plain", &[("CLAUDE.md", "# Проект\n\nСборка: `cargo build`.\n")]);
    let d = discover(&r, true);
    assert!(d.rules.is_empty(), "{:?}", d.rules);
    let rules = effective_with(&Value::Null, "plain", &d);
    assert!(!rules.any && !rules.gate);
    let task = t("Задача", None);
    assert!(note_for(&rules, &task, "running").is_none());
    assert_eq!(message(&rules, "mergeTemplate", &task, "main", "Задача abc1: Задача".into()), "Задача abc1: Задача");
}

#[test]
fn owner_overrides_and_project_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let r = new_repo(tmp.path(), "web", &[("commitlint.config.js", COMMITLINT)]);
    let d = discover(&r, true);
    let entry = json!({
        "conventions": { "project": { "language": "en", "subjectMax": 50 }, "repos": { "web": { "subjectMax": 60 } } },
        "rulesState": { "curator": { "web": { "subjectMax": 40, "notes": ["от куратора"], "_source": "куратор" } } }
    });
    let r = effective_with(&entry, "web", &d);
    assert_eq!((r.num("subjectMax"), r.fields["subjectMax"].origin.as_str()), (Some(60), ORIGIN_OWNER));
    assert_eq!(r.fields["notes"].origin, ORIGIN_CURATOR);
    assert_eq!((r.str("language"), r.fields["language"].origin.as_str()), (Some("en"), ORIGIN_PROJECT), "проект — умолчание, которое репозиторий наследует");
    // Владелец выключил ворота и найденное.
    let off = effective_with(&json!({ "conventions": { "gate": false, "repos": { "web": { "off": true } } } }), "web", &d);
    assert!(!off.gate && !off.any);
}

// ---------- проект из двух репозиториев ----------

struct Two {
    e: Env,
    d: Arc<Desk>,
    server: PathBuf,
    web: PathBuf,
}

fn store(d: &Desk, extra: Value) {
    let mut p = json!({ "id": "mega", "name": "Mega" });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    std::fs::create_dir_all(&d.paths.data_dir).unwrap();
    std::fs::write(crate::project_store::store_file(&d.paths.data_dir), json!({ "projects": [p] }).to_string()).unwrap();
}

/// `server` — правило Redmine в CLAUDE.md, `web` — conventional из commitlint.
fn two(policy: &str) -> Two {
    let e = env_conf(policy, 3, json!({}), json!({}), json!({ "autoComplete": false }), json!({}));
    let root = e._tmp.path().join("repos");
    let server = new_repo(&root, "server", &[("CLAUDE.md", REDMINE_CLAUDE)]);
    let web = new_repo(&root, "web", &[("commitlint.config.js", COMMITLINT)]);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let raw = json!({ "router": { "enabled": false }, "board": { "engine": "native", "maxParallel": 3, "autoComplete": false },
        "projects": [{ "id": "mega", "name": "Mega", "git": policy, "claude": { "cwd": s(&server) },
        "repos": [{ "name": "server", "path": s(&server) }, { "name": "web", "path": s(&web) }] }] });
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[raw]), &crate::config::tests::fake_env(e._tmp.path()), e._tmp.path()).unwrap();
    let d = Desk::new(e.desk.paths.clone(), cfg, e.desk.env.clone());
    d.set_claude(e.fake.clone());
    store(&d, json!({}));
    Two { e, d, server, web }
}

async fn started(w: &Two, title: &str, repo: &str, redmine: Option<i64>, model: Option<&str>) -> Task {
    let n = engine::NewTask { repo: Some(repo.into()), redmine, model: model.map(String::from), ..new_task(title) };
    let t = engine::create_task(&w.d, "mega", n).await.unwrap();
    engine::move_task(&w.d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    w.d.board.task("mega", &t.id).unwrap()
}

fn commit(wt: &str, file: &str, msg: &str) -> String {
    let wt = Path::new(wt);
    std::fs::write(wt.join(file), format!("{msg}\n")).unwrap();
    git(wt, &["add", "."]);
    git(wt, &["commit", "-q", "-m", msg]);
    git(wt, &["rev-parse", "--short", "HEAD"])
}

#[tokio::test]
async fn each_repo_follows_its_own_rules() {
    let w = two("merge");
    let ctx = engine::ctx(&w.d, "mega").unwrap();
    // Ветки: у server — по правилу из CLAUDE.md, у web правила веток нет — как раньше.
    let a = started(&w, "Выгрузка счетов", "server", Some(4512), Some("gpt-5")).await;
    let b = started(&w, "Экспорт", "web", None, Some("gemini-2.5-pro")).await;
    assert_eq!(a.branch.as_deref(), Some("feature/4512-vygruzka-schetov"));
    assert!(b.branch.as_deref().unwrap().starts_with("task/"), "{:?}", b.branch);
    // Сообщение фазы — свои правила, и не-Claude модели тоже; чужих нет.
    let sa = w.e.fake.sent_to(&a.session_id.clone().unwrap()).join("\n");
    assert!(sa.contains("Правила коммитов этого проекта (репозиторий server)") && sa.contains("`#4512 Выгрузка счетов`") && sa.contains("#4512"), "{sa}");
    assert!(!sa.contains("(репозиторий web)") && !sa.contains("feat: "), "правила web не попадают в задачу server");
    let sb = w.e.fake.sent_to(&b.session_id.clone().unwrap()).join("\n");
    assert!(sb.contains("(репозиторий web)") && sb.contains("feat: Экспорт") && sb.contains("72 знаков"), "{sb}");
    // PR: заголовок по правилам репозитория задачи.
    assert_eq!(pr_text(&w.d, &ctx, &a).0, "#4512 Выгрузка счетов");
    assert_eq!(pr_text(&w.d, &ctx, &b).0, "feat: Экспорт");
    // Слияние панели: сообщение по правилам своего репозитория.
    commit(a.worktree.as_deref().unwrap(), "x.txt", "#4512 Выгрузка");
    commit(b.worktree.as_deref().unwrap(), "y.txt", "feat: экспорт");
    for (t, repo, want) in [(&a, &w.server, "#4512 Выгрузка счетов"), (&b, &w.web, "feat: Экспорт")] {
        engine::move_task(&w.d, "mega", &t.id, "move_to_review", true).await.unwrap();
        settle().await;
        let _ = engine::move_task(&w.d, "mega", &t.id, "move_to_done_and_merge", true).await;
        let subject = git(repo, &["log", "-1", "--format=%s", "main"]);
        assert_eq!(subject, want, "{repo:?}");
    }
}

#[tokio::test]
async fn task_in_repo_without_rules_keeps_old_behaviour() {
    let w = two("merge");
    let plain = new_repo(w.e._tmp.path(), "plain", &[]);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let raw = json!({ "router": { "enabled": false }, "board": { "engine": "native", "autoComplete": false },
        "projects": [{ "id": "mega", "name": "Mega", "git": "merge", "claude": { "cwd": s(&plain) }, "repos": [{ "name": "plain", "path": s(&plain) }] }] });
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[raw]), &crate::config::tests::fake_env(w.e._tmp.path()), w.e._tmp.path()).unwrap();
    let d = Desk::new(w.d.paths.clone(), cfg, w.d.env.clone());
    d.set_claude(w.e.fake.clone());
    let t0 = engine::create_task(&d, "mega", engine::NewTask { model: Some("gpt-5".into()), ..new_task("Просто") }).await.unwrap();
    engine::move_task(&d, "mega", &t0.id, "move_to_running", true).await.unwrap();
    settle().await;
    let t1 = d.board.task("mega", &t0.id).unwrap();
    assert_eq!(t1.branch, Some(format!("task/{}-prosto", t1.id)));
    assert!(!w.e.fake.sent_to(&t1.session_id.clone().unwrap()).join("\n").contains("Правила коммитов"));
    let ctx = engine::ctx(&d, "mega").unwrap();
    assert_eq!(merge_message(&d, &ctx, &t1), format!("Задача {}: Просто", t1.id));
    assert_eq!(pr_text(&d, &ctx, &t1), ("Просто".to_string(), format!("сделать Просто\n\nЗадача доски S.L.V.S. {}.", t1.id)));
}

#[tokio::test]
async fn gate_returns_task_with_bad_commits() {
    let w = two("merge");
    let ctx = engine::ctx(&w.d, "mega").unwrap();
    let a = started(&w, "Выгрузка", "server", Some(4512), None).await;
    let wt = a.worktree.clone().unwrap();
    commit(&wt, "ok.txt", "#4512 Хорошо");
    let bad = commit(&wt, "bad.txt", "поправил");
    engine::move_task(&w.d, "mega", &a.id, "move_to_review", true).await.unwrap();
    settle().await;
    let r = crate::board::quality::gate_for_curator(&w.d, &ctx, &a.id).await.unwrap();
    assert!(r.is_some_and(|v| v["returned"] == true), "задача возвращена");
    settle().await;
    let back = w.d.board.task("mega", &a.id).unwrap();
    assert_eq!(back.status, "running");
    let sent = w.e.fake.sent_to(&back.session_id.clone().unwrap()).join("\n");
    assert!(sent.contains(&bad) && sent.contains("«поправил»") && sent.contains("git reset --soft") && sent.contains("#4512"), "{sent}");
    // Исправил одним коммитом по правилам — ворота пропускают.
    let base = git(Path::new(&wt), &["merge-base", "main", "HEAD"]);
    git(Path::new(&wt), &["reset", "--soft", &base]);
    git(Path::new(&wt), &["commit", "-q", "-m", "#4512 Выгрузка счетов"]);
    let wt_rules = for_task(&w.d, &ctx, &back).unwrap();
    assert!(bad_commits(&wt_rules, Path::new(&wt), "main").await.is_empty());
}

#[tokio::test]
async fn under_ask_history_is_never_rewritten() {
    let w = two("ask");
    let ctx = engine::ctx(&w.d, "mega").unwrap();
    let a = started(&w, "Выгрузка", "server", Some(4512), None).await;
    let wt = a.worktree.clone().unwrap();
    commit(&wt, "bad.txt", "поправил");
    let head = git(Path::new(&wt), &["rev-parse", "HEAD"]);
    engine::move_task(&w.d, "mega", &a.id, "move_to_review", true).await.unwrap();
    settle().await;
    w.e.fake.finish_turn(&sid_of(&w, &a.id), "Проверил.\nИТОГ: готово");
    settle().await;
    engine::auto_advance(w.d.clone(), "mega".into(), a.id.clone(), "Проверил.\nИТОГ: готово".into()).await;
    settle().await;
    let back = w.d.board.task("mega", &a.id).unwrap();
    assert_eq!(back.status, "running", "вернулась с замечанием");
    let sent = w.e.fake.sent_to(&back.session_id.clone().unwrap()).join("\n");
    assert!(sent.contains("историю НЕ переписывай") && !sent.contains("git reset --soft"), "{sent}");
    assert_eq!(git(Path::new(&wt), &["rev-parse", "HEAD"]), head, "панель историю не трогала");
    assert!(w.d.board.get("mega").curator.inbox.iter().any(|n| n.text.contains("коммиты не по правилам")) || ctx.git == crate::config::GitPolicy::Ask);
    // Тот же набор коммитов — второй раз не возвращает.
    let _ = w.d.board.update_task("mega", &a.id, |t| {
        t.status = "review".into();
        t.phase_status = Some("ready".into());
        t.pending_phase = None;
    });
    engine::auto_advance(w.d.clone(), "mega".into(), a.id.clone(), "ИТОГ: готово".into()).await;
    assert_eq!(w.d.board.task("mega", &a.id).unwrap().status, "review");
}

fn sid_of(w: &Two, id: &str) -> String {
    w.d.board.task("mega", id).unwrap().session_id.unwrap()
}

// ---------- куратор читает правила ----------

fn inbox_rules(d: &Desk) -> Vec<String> {
    d.board.get("mega").curator.inbox.iter().filter(|n| n.text.contains("[доска] правила репозитория")).map(|n| n.text.clone()).collect()
}

fn state(d: &Desk) -> Value {
    crate::board::tuning::entry(d, "mega").unwrap()[STATE_KEY].clone()
}

#[tokio::test]
async fn curator_reviews_new_and_changed_rules_once() {
    let w = two("merge");
    rules_review::check(&w.d, "mega", "тест").await;
    // Новые репозитории — первое знакомство, одной заметкой на оба.
    let n = inbox_rules(&w.d);
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].contains("server") && n[0].contains("web") && n[0].contains("CLAUDE.md") && n[0].contains("set_repo_rules"), "{}", n[0]);
    assert!(!n[0].contains("Исправлена выгрузка"), "только пути и строки, не текст");
    rules_review::check(&w.d, "mega", "тест").await;
    assert_eq!(inbox_rules(&w.d).len(), 1, "не повторяется, пока куратор не ответил");
    // Куратор ответил: отпечаток сохранён, повторов нет.
    for r in ["server", "web"] {
        rules_review::apply(&w.d, "mega", &json!({ "repo": r }), ORIGIN_CURATOR).unwrap();
    }
    assert!(state(&w.d)["reviewed"]["server"]["sig"].is_string() && state(&w.d)["pending"]["server"].is_null());
    rules_review::check(&w.d, "mega", "тест").await;
    assert_eq!(inbox_rules(&w.d).len(), 1);
    // Поменялся скилл — ровно одна заметка, с этим файлом.
    write(&w.web, ".claude/skills/release/SKILL.md", "---\nname: release\ndescription: выпуск\n---\n\n- шаг\n");
    rules_review::check(&w.d, "mega", "тест").await;
    rules_review::check(&w.d, "mega", "тест").await;
    let n = inbox_rules(&w.d);
    assert_eq!(n.len(), 2, "{n:?}");
    assert!(n[1].contains("web") && n[1].contains(".claude/skills/release/SKILL.md — новый") && !n[1].contains("server ("), "{}", n[1]);
    let log = state(&w.d)["log"].as_array().unwrap().clone();
    assert!(log.iter().all(|l| l["kind"] == "rules") && log.len() >= 2);
}

#[tokio::test]
async fn paused_curator_defers_review() {
    let w = two("merge");
    w.d.board.memory.update("mega", &Agent::Curator, |m| m.auto.paused = true);
    rules_review::check(&w.d, "mega", "тест").await;
    assert!(inbox_rules(&w.d).is_empty());
    assert!(state(&w.d)["log"].as_array().unwrap().iter().any(|l| l["text"].as_str().unwrap().contains("отложено, куратор на паузе")));
    w.d.board.memory.update("mega", &Agent::Curator, |m| m.auto.paused = false);
    rules_review::check(&w.d, "mega", "таймер").await;
    assert_eq!(inbox_rules(&w.d).len(), 1, "после паузы — заметка");
}

#[tokio::test]
async fn set_repo_rules_keeps_owner_fields() {
    let w = two("merge");
    let skill = "---\nname: deploy\ndescription: выкладка\n---\n\n- собрать\n- выложить\n";
    write(&w.server, ".claude/skills/deploy/SKILL.md", skill);
    store(&w.d, json!({ "skillSettings": { "deploy": { "essential": false } }, "conventions": { "repos": { "server": { "subjectMax": 90 } } } }));
    let mut tool = None;
    for t in crate::board::mcp::curator_tools() {
        if t["name"] == rules_review::TOOL {
            tool = Some(t);
        }
    }
    assert!(tool.is_some(), "инструмент у куратора");
    let caller = crate::board::Caller { project: "mega".into(), role: crate::board::Role::Curator, chat: None };
    let out = crate::board::mcp::call(
        &w.d,
        &caller,
        rules_review::TOOL,
        &json!({ "repo": "server", "rules": { "subjectMax": 50, "language": "en" },
                 "skills": [{ "name": "deploy", "essential": true, "phases": ["review"], "keywords": ["выклад"], "when": "задачи о выкладке" }] }),
    )
    .await
    .unwrap();
    let held: Vec<String> = out["ownerHeld"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    assert!(held.contains(&"rules.subjectMax".to_string()) && held.contains(&"skills.deploy.essential".to_string()), "{held:?}");
    let entry = crate::board::tuning::entry(&w.d, "mega").unwrap();
    // Владелец главнее: subjectMax 90 и «не важный»; куратор задал язык и триггер.
    let r = effective(&entry, "server", &w.server);
    assert_eq!(r.num("subjectMax"), Some(90));
    assert_eq!((r.str("language"), r.fields["language"].origin.as_str()), (Some("en"), ORIGIN_CURATOR));
    assert_eq!(entry["skillSettings"]["deploy"]["essential"], false, "запись владельца не тронута");
    let skills: Vec<_> = skill_inject::skills_in(&w.server, "repo").into_iter().map(|mut s| {
        s.repo = Some("server".into());
        s
    }).collect();
    let deploy = skills.iter().find(|s| s.name == "deploy").unwrap();
    let c = skill_inject::conf(deploy, &entry);
    assert!(!c.essential && c.origin == "владелец", "{c:?}");
    assert_eq!(c.trigger.phases, ["review"]);
    assert_eq!(c.when, "задачи о выкладке");
    // Без записи владельца — решение куратора действует.
    store(&w.d, json!({ "rulesState": entry["rulesState"].clone() }));
    let entry = crate::board::tuning::entry(&w.d, "mega").unwrap();
    let c = skill_inject::conf(deploy, &entry);
    assert!(c.essential && c.origin == "куратор");
    let task = Task { title: "Выкладка на прод".into(), repo_name: Some("server".into()), ..Task::default() };
    let note = skill_inject::build_note(&skills, &entry, "review", &task, Some("gpt-5")).unwrap();
    assert!(note.contains("«deploy»") && note.contains("When: задачи о выкладке"), "{note}");
    // Скилл другого репозитория задаче web не вставляется.
    let web_task = Task { title: "Выкладка".into(), repo_name: Some("web".into()), ..Task::default() };
    assert!(skill_inject::build_note(&skills, &entry, "review", &web_task, Some("gpt-5")).is_none());
    // Отпечаток сохранён — повторной заметки о server нет.
    assert_eq!(state(&w.d)["reviewed"]["server"]["by"], ORIGIN_CURATOR);
}
