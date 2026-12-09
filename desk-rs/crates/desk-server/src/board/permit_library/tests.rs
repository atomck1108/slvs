use super::*;
use std::path::Path;

use serde_json::{json, Value};

use crate::board::tests::{env_board, new_task, settle, Env};
use crate::board::{engine, permit_learn, permits, session};
use crate::claude_api::{ApprovalRequest, PermissionAnswer};

fn req(id: &str, session: &str, task: Option<&str>, tool: &str, detail: &str, dangerous: bool) -> ApprovalRequest {
    ApprovalRequest {
        request_id: id.into(),
        session_id: session.into(),
        project_id: "mega".into(),
        task_key: task.map(session::task_key),
        session_title: "Задача · x".into(),
        tool_name: tool.into(),
        what: format!("{tool}: {detail}"),
        url: "#/p/mega".into(),
        tag: format!("perm:{session}"),
        model: None,
        dangerous,
        detail: detail.into(),
        ..Default::default()
    }
}

fn scope() -> Scope {
    Scope { worktree: "/w/repo/.slvs/worktrees/1-x".into(), project: vec!["/w/repo".into()], home: "/home/u".into() }
}

fn pats(list: &[(&str, Risk)]) -> Vec<(String, Pat, Risk)> {
    list.iter().map(|(p, r)| (canonical(p), parse(p).unwrap(), *r)).collect()
}

#[test]
fn patterns_validated_and_canonical() {
    for bad in ["Bash", "Bash(*)", "Bash(:*)", "Bash(git:*)", "Bash(python:*)", "Bash(sh *)", "Edit", "Edit(/**)", "Edit(~/**)", "Read(**)", "Bash(ls; rm:*)", "WebFetch(domain:*)"] {
        assert!(parse(bad).is_err(), "{bad} должен быть отклонён");
    }
    assert_eq!(canonical("Bash(cargo test *)"), "Bash(cargo test:*)");
    assert_eq!(canonical("Bash(cargo  test*)"), "Bash(cargo test:*)");
    assert_eq!(canonical("Bash(make)"), "Bash(make)");
    assert_eq!(parse("Edit(<worktree>/**)").unwrap(), Pat::Path { tool: "Edit".into(), glob: "<worktree>/**".into() });
    assert_eq!(parse("mcp__clickhouse").unwrap(), Pat::Tool("mcp__clickhouse".into()));
}

#[test]
fn library_seeded_from_current_allows() {
    let lib = seeded();
    let mut ids: Vec<&str> = lib.iter().map(|e| e.id.as_str()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), lib.len(), "id записей уникальны");
    for e in &lib {
        assert!(parse(&e.pattern).is_ok(), "{}: {:?}", e.pattern, parse(&e.pattern));
        assert!(CATEGORIES.contains(&e.category.as_str()), "{}", e.category);
    }
    // Пресет git `merge` и инструменты агентов задач — в библиотеке с источником.
    for p in ["Bash(git add *)", "Bash(git commit *)", "Bash(git push *)", "Bash(git merge *)", "Bash(git fetch *)", "Bash(git pull *)", "Bash(gh pr *)", "Bash(glab mr *)"] {
        assert!(lib.iter().any(|e| e.pattern == canonical(p)), "{p}");
    }
    assert_eq!(lib.iter().find(|e| e.pattern == "Bash(git push:*)").unwrap().risk, Risk::Publish);
    // Опасное помечено и правилами автономии.
    let home = Path::new("/home/u");
    for e in lib.iter().filter(|e| e.category == CAT_DANGER) {
        assert!(is_danger(e, home).is_some(), "{}", e.pattern);
    }
    assert!(is_danger(lib.iter().find(|e| e.id == "build.cargo-test").unwrap(), home).is_none());
    // `allow` из настроек Claude Code — записями с источником.
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join(".claude")).unwrap();
    std::fs::write(d.path().join(".claude/settings.json"), r#"{"permissions":{"allow":["Bash(just build:*)","Bash(*)","Bash(git add *)"]}}"#).unwrap();
    let (all, _) = library(&json!({}), d.path(), &[]);
    let e = all.iter().find(|e| e.pattern == "Bash(just build:*)").expect("из settings.json");
    assert_eq!(e.source, "~/.claude/settings.json");
    assert!(!all.iter().any(|e| e.pattern == "Bash(*)"), "слишком широкое не попадает");
    assert_eq!(all.iter().filter(|e| e.pattern == "Bash(git add:*)").count(), 1, "без повторов");
}

#[test]
fn covers_parts_paths_danger_and_publish() {
    let p = pats(&[("Bash(cargo test:*)", Risk::Write), ("Edit(<worktree>/**)", Risk::Write), ("WebFetch(domain:docs.rs)", Risk::Network)]);
    let s = scope();
    let ok = |r: &ApprovalRequest| covers(&p, r, &s).is_some();
    assert!(ok(&req("1", "s", None, "Bash", "cargo test -p x && timeout 60 cargo test --doc", false)));
    assert!(!ok(&req("1", "s", None, "Bash", "cd /w/repo/.slvs/worktrees/1-x && cargo test", false)), "cd не разрешён — команда целиком не покрыта");
    assert!(!ok(&req("1", "s", None, "Bash", "cargo test; rm -rf x", false)));
    assert!(!ok(&req("1", "s", None, "Bash", "cargo test > /etc/x", false)), "запись в файл");
    assert!(!ok(&req("1", "s", None, "Bash", "cargo test --manifest-path /etc/Cargo.toml", false)), "путь вне проекта");
    assert!(!ok(&req("1", "s", None, "Bash", "cargo test", true)), "опасное — никогда");
    assert!(!ok(&req("1", "s", None, "Bash", "cargo testx", false)));
    assert!(ok(&req("1", "s", None, "Edit", r#"{"file_path":"/w/repo/.slvs/worktrees/1-x/src/a.rs"}"#, false)));
    assert!(!ok(&req("1", "s", None, "Edit", r#"{"file_path":"/w/repo/src/a.rs"}"#, false)), "основное дерево — не worktree");
    assert!(!ok(&req("1", "s", None, "Edit", r#"{"file_path":"/w/repo/.slvs/worktrees/1-x/../../x"}"#, false)));
    assert!(ok(&req("1", "s", None, "WebFetch", r#"{"url":"https://docs.rs/serde"}"#, false)));
    assert!(!ok(&req("1", "s", None, "WebFetch", r#"{"url":"https://evil.example/docs.rs"}"#, false)));
    // Публикация — только записью «публикация».
    let learned = pats(&[("Bash(gh pr create:*)", Risk::Write)]);
    assert!(covers(&learned, &req("1", "s", None, "Bash", "gh pr create --fill", false), &s).is_none());
    let publish = pats(&[("Bash(gh pr create:*)", Risk::Publish)]);
    assert!(covers(&publish, &req("1", "s", None, "Bash", "gh pr create --fill", false), &s).is_some());
    let danger = pats(&[("Bash(cargo test:*)", Risk::Danger)]);
    assert!(covers(&danger, &req("1", "s", None, "Bash", "cargo test", false), &s).is_none());
}

#[test]
fn learn_pattern_normalises_and_refuses() {
    let s = scope();
    let l = |tool: &str, d: &str, danger: bool| permit_learn::learn_pattern(&req("1", "s", None, tool, d, danger), &s);
    assert_eq!(l("Bash", "cargo test -p desk-server", false).as_deref(), Some("Bash(cargo test:*)"));
    assert_eq!(l("Bash", "timeout 60 npm run lint -- --fix", false).as_deref(), Some("Bash(npm run lint:*)"));
    assert_eq!(l("Bash", "make", false).as_deref(), Some("Bash(make)"));
    assert_eq!(l("Bash", "rm -rf build", false), None, "удаление не выучивается");
    assert_eq!(l("Bash", "git push origin x", false), None, "публикация");
    assert_eq!(l("Bash", "cargo test", true), None, "опасное");
    assert_eq!(l("Bash", "cargo test && ls", false), None, "составная команда");
    assert_eq!(l("Bash", "python -c 'print(1)'", false), None, "шире свидетельства");
    assert_eq!(l("Bash", "cat /etc/passwd", false), None, "вне папок проекта");
    assert_eq!(l("Edit", r#"{"file_path":"/w/repo/.slvs/worktrees/1-x/src/a/b.rs"}"#, false).as_deref(), Some("Edit(<worktree>/src/**)"));
    assert_eq!(l("MultiEdit", r#"{"file_path":"/w/repo/.slvs/worktrees/1-x/Cargo.toml"}"#, false).as_deref(), Some("Edit(<worktree>/Cargo.toml)"));
    assert_eq!(l("Edit", r#"{"file_path":"/home/u/.bashrc"}"#, false), None);
    assert_eq!(l("WebFetch", r#"{"url":"https://docs.rs/x"}"#, false).as_deref(), Some("WebFetch(domain:docs.rs)"));
    assert!(permit_learn::should_propose(&permit_learn::Stat { allows: 3, denies: 0, dismissed: false }, 3));
    assert!(!permit_learn::should_propose(&permit_learn::Stat { allows: 9, denies: 1, dismissed: false }, 3), "после отказа — нет");
    assert!(!permit_learn::should_propose(&permit_learn::Stat { allows: 2, denies: 0, dismissed: false }, 3));
    assert!(!permit_learn::should_propose(&permit_learn::Stat { allows: 9, denies: 0, dismissed: true }, 3));
    assert!(!permit_learn::should_propose(&permit_learn::Stat { allows: 9, denies: 0, dismissed: false }, 0), "0 — не предлагать");
}

// ---------- с панелью ----------

fn write_store(e: &Env, git: &str) -> String {
    let repo = e.repo.to_string_lossy().into_owned();
    let store = json!({ "version": 1, "projects": [
        { "id": "mega", "name": "Mega", "repos": [repo], "git": git, "claude": { "cwd": repo } },
        { "id": "other", "name": "Other", "repos": [], "git": "ask" }
    ]});
    let text = serde_json::to_string_pretty(&store).unwrap();
    std::fs::create_dir_all(&e.desk.paths.data_dir).unwrap();
    std::fs::write(crate::project_store::store_file(&e.desk.paths.data_dir), &text).unwrap();
    text
}

async fn running_task(e: &Env) -> (String, String) {
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task("разрешения")).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let _ = session::ensure_curator(&d, "mega", None).await.unwrap();
    let agent = d.board.task("mega", &t.id).unwrap().session_id.unwrap();
    (t.id, agent)
}

fn state_of(v: &Value, id: &str) -> String {
    v["entries"].as_array().unwrap().iter().find(|e| e["id"] == id).map(|e| e["state"].as_str().unwrap().to_string()).unwrap_or_default()
}

#[tokio::test]
async fn migration_keeps_builtin_allows_and_enables_nothing() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    let text = write_store(&e, "merge");
    let v = view(&e.desk, "mega").unwrap();
    // Пресет git `merge` и инструменты агентов — отмечены как встроенные, не включены заново.
    assert_eq!(state_of(&v, "pub.push"), "builtin");
    assert_eq!(state_of(&v, "git.add"), "builtin");
    assert_eq!(state_of(&v, "build.cargo-test"), "off");
    assert_eq!(state_of(&v, "danger.sudo"), "danger");
    assert_eq!(std::fs::read_to_string(crate::project_store::store_file(&e.desk.paths.data_dir)).unwrap(), text, "просмотр ничего не пишет");
    assert!(enabled_patterns(&e.desk, "mega").is_empty(), "ничего не включено само");
    // У `ask` пресета публикации нет: запись публикации выключена.
    let e2 = env_board("ask", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    write_store(&e2, "ask");
    assert_eq!(state_of(&view(&e2.desk, "mega").unwrap(), "pub.push"), "off");
}

#[tokio::test]
async fn bulk_toggle_never_enables_publish_or_danger() {
    let e = env_board("ask", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    write_store(&e, "ask");
    let v = bulk(&e.desk, "mega", &json!({ "on": true, "category": CAT_PUBLISH })).unwrap();
    assert_eq!(state_of(&v, "pub.gh-pr-create"), "off", "публикация — только по одной записи");
    let v = bulk(&e.desk, "mega", &json!({ "on": true, "category": CAT_BUILD })).unwrap();
    assert_eq!(state_of(&v, "build.cargo-test"), "on");
    assert_eq!(state_of(&v, "build.make"), "on");
    assert_eq!(state_of(&v, "read.ls"), "off", "другие категории не тронуты");
    let v = bulk(&e.desk, "mega", &json!({ "on": true, "safe": true })).unwrap();
    assert_eq!(state_of(&v, "read.ls"), "on");
    assert_eq!(state_of(&v, "net.curl"), "off", "«безопасное» — только чтение и правки");
    assert_eq!(state_of(&v, "danger.sudo"), "danger");
    assert!(save_project(&e.desk, "mega", &json!({ "allow": ["danger.sudo"] })).is_err(), "опасное не включить");
    let v = bulk(&e.desk, "mega", &json!({ "on": false, "category": CAT_BUILD })).unwrap();
    assert_eq!(state_of(&v, "build.cargo-test"), "off");
    let v = bulk(&e.desk, "mega", &json!({ "on": false })).unwrap();
    assert_eq!(state_of(&v, "read.ls"), "off", "«Снять все»");
}

#[tokio::test]
async fn enabled_entry_auto_allows_before_routing() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    write_store(&e, "merge");
    let (tid, agent) = running_task(&e).await;
    let d = e.desk.clone();
    save_project(&d, "mega", &json!({ "allow": ["build.cargo-test"] })).unwrap();
    permits::on_new(&d, req("r1", &agent, Some(&tid), "Bash", "cargo test -p x", false), "Mega".into()).await;
    assert!(d.board.permits.lock().unwrap().is_empty(), "куратору не ушло");
    assert!(d.approvals.pending().is_empty(), "владельцу не ушло");
    assert!(matches!(&e.fake.answers.lock().unwrap()[..], [(s, r, PermissionAnswer::Allow { .. })] if *s == agent && r == "r1"));
    let t = d.board.task("mega", &tid).unwrap();
    assert!(t.history.iter().any(|h| h.kind == "permit-rule" && h.text.contains("Bash(cargo test:*)")), "в журнале — permit-rule");
    // Опасное не разрешается и включённой записью.
    permits::on_new(&d, req("r2", &agent, Some(&tid), "Bash", "cargo test", true), "Mega".into()).await;
    assert!(d.board.permits.lock().unwrap().contains_key("r2"), "опасное — куратору, не записью");
    assert_eq!(e.fake.answers.lock().unwrap().len(), 1, "опасному никто не ответил");
}

#[tokio::test]
async fn publish_entry_under_ask_only_when_enabled_explicitly() {
    let e = env_board("ask", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    write_store(&e, "ask");
    let d = e.desk.clone();
    permits::on_new(&d, req("p1", "chat", None, "Bash", "gh pr create --fill", false), "Mega".into()).await;
    assert!(d.approvals.get("p1").is_some(), "без записи — владельцу");
    save_project(&d, "mega", &json!({ "allow": ["pub.gh-pr-create"] })).unwrap();
    assert_eq!(state_of(&view(&d, "mega").unwrap(), "pub.gh-pr-create"), "on");
    permits::on_new(&d, req("p2", "chat", None, "Bash", "gh pr create --fill", false), "Mega".into()).await;
    assert!(d.approvals.get("p2").is_none(), "запись включена владельцем явно — разрешено");
    permits::on_new(&d, req("p3", "chat", None, "Bash", "git push origin main", false), "Mega".into()).await;
    assert!(d.approvals.get("p3").is_some(), "другая публикация — по-прежнему владельцу");
}

#[tokio::test]
async fn custom_entry_persists_for_new_projects_and_hides() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    write_store(&e, "merge");
    let dd = &e.desk.paths.data_dir;
    assert!(save_custom(dd, &json!({ "pattern": "Bash(*)", "risk": "write" }), "custom").is_err());
    assert!(save_custom(dd, &json!({ "pattern": "Bash(cargo test *)", "risk": "write" }), "custom").is_err(), "уже есть");
    let c = save_custom(dd, &json!({ "pattern": "Bash(just build *)", "category": CAT_BUILD, "sub": "just", "description": "just build", "risk": "write" }), "custom").unwrap();
    assert_eq!(c.pattern, "Bash(just build:*)");
    // Библиотека общая: запись в хранилище вне проектов, у любого проекта (и нового) видна выключенной.
    let store = crate::project_store::read_store(dd).unwrap();
    assert!(store[LIVE_TOP]["custom"].as_array().unwrap().iter().any(|x| x["id"] == c.id.as_str()));
    assert!(library(&store, Path::new("/nonexistent"), &[]).0.iter().any(|x| x.id == c.id));
    assert_eq!(state_of(&view(&e.desk, "mega").unwrap(), &c.id), "off");
    assert!(project_perms(dd, "other").allow.is_empty());
    save_project(&e.desk, "mega", &json!({ "allow": [c.id.clone()] })).unwrap();
    assert!(enabled_patterns(&e.desk, "mega").iter().any(|(p, _, _)| p == "Bash(just build:*)"));
    // Правка своей записи; встроенную — только скрыть.
    save_custom(dd, &json!({ "id": c.id, "pattern": "Bash(just build *)", "description": "сборка just", "risk": "write" }), "custom").unwrap();
    assert!(save_custom(dd, &json!({ "id": "read.ls", "pattern": "Bash(ls:*)", "risk": "read" }), "custom").is_err());
    assert!(remove_or_hide(dd, "read.ls", None).is_err(), "встроенную не удалить");
    remove_or_hide(dd, "read.ls", Some(true)).unwrap();
    let v = view(&e.desk, "mega").unwrap();
    assert!(v["entries"].as_array().unwrap().iter().any(|x| x["id"] == "read.ls" && x["hidden"] == true));
    remove_or_hide(dd, &c.id, None).unwrap();
    assert!(enabled_patterns(&e.desk, "mega").is_empty(), "удалённая запись снята и у проектов");
    // Правки разрешений не требуют перезапуска.
    assert_eq!(view(&e.desk, "mega").unwrap()["stored"], true);
}

#[tokio::test]
async fn curator_allows_become_rule_after_n_and_rule_auto_allows() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": false }));
    write_store(&e, "merge");
    let (tid, agent) = running_task(&e).await;
    let d = e.desk.clone();
    let card = permit_learn::card_id("mega", "Bash(cargo bench:*)");
    for i in 0..3 {
        let id = format!("b{i}");
        permits::on_new(&d, req(&id, &agent, Some(&tid), "Bash", &format!("cargo bench --bench b{i}"), false), "Mega".into()).await;
        assert!(d.board.permits.lock().unwrap().contains_key(&id), "к куратору");
        assert!(d.approvals.get(&card).is_none(), "после {i} разрешений — рано");
        permits::answer(&d, "mega", &tid, &id, "allow", "", None).await.unwrap();
    }
    let a = d.approvals.get(&card).expect("после 3 разрешений — карточка владельцу");
    assert_eq!((a.kind, a.summary.as_str()), (crate::approvals::ApprovalKind::Rule, "Bash(cargo bench:*)"));
    // Отказ по другому шаблону — предложения нет никогда.
    for i in 0..4 {
        let id = format!("n{i}");
        permits::on_new(&d, req(&id, &agent, Some(&tid), "Bash", "npm run deploy", false), "Mega".into()).await;
        permits::answer(&d, "mega", &tid, &id, if i == 0 { "deny" } else { "allow" }, "", None).await.unwrap();
    }
    assert!(d.approvals.get(&permit_learn::card_id("mega", "Bash(npm run deploy)")).is_none());
    // Публикация не выучивается (merge: куратору, но правила нет).
    for i in 0..3 {
        let id = format!("g{i}");
        permits::on_new(&d, req(&id, &agent, Some(&tid), "Bash", "git push origin task/x", false), "Mega".into()).await;
        permits::answer(&d, "mega", &tid, &id, "allow", "", None).await.unwrap();
    }
    assert!(!d.approvals.pending().iter().any(|a| a.summary.contains("push")));
    // Владелец принял — правило работает до маршрута.
    let reply = permit_learn::decide(&d, &card, true, "ui").unwrap();
    assert!(!reply.already);
    assert_eq!(project_perms(&d.paths.data_dir, "mega").learned, vec!["Bash(cargo bench:*)"]);
    permits::on_new(&d, req("x1", &agent, Some(&tid), "Bash", "cargo bench", false), "Mega".into()).await;
    assert!(!d.board.permits.lock().unwrap().contains_key("x1"), "выученное правило разрешило само");
    // Владелец убрал правило — снова через куратора.
    save_project(&d, "mega", &json!({ "learned": [] })).unwrap();
    permits::on_new(&d, req("x2", &agent, Some(&tid), "Bash", "cargo bench", false), "Mega".into()).await;
    assert!(d.board.permits.lock().unwrap().contains_key("x2"));
}

#[test]
fn obsolete_agtx_permissions_not_imported() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("settings.local.json");
    std::fs::write(&f, serde_json::json!({ "permissions": { "allow": ["mcp__agtx__move_task", "mcp__agtx__create_tasks_batch", "Bash(cargo test:*)"] } }).to_string()).unwrap();
    let store = serde_json::json!({ "projects": [] });
    let (all, _) = super::library(&store, tmp.path(), &[("Gearsmiths/.claude/settings.local.json".into(), f)]);
    assert!(!all.iter().any(|e| e.pattern.starts_with("mcp__agtx__")), "записи убранной доски agtx не показываются");
    assert!(super::obsolete("mcp__agtx__update_task") && !super::obsolete("mcp__slvs__create_task"));
}
