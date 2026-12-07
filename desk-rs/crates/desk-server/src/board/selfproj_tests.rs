//! S.L.V.S. как проект: запись проекта из `install.json`, защищённые пути в воротах, отправка слияний в origin.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tower::ServiceExt;

use super::decisions::Target;
use super::store::Task;
use super::tests::{env_board, new_task, settle, Env};
use super::{engine, selfproj};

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

/// Доска `mega` с автопутём и записью проекта в `projects.json` (ключи `extra` — поверх).
fn env_p(extra: Value) -> Env {
    let e = env_board("merge", 3, json!({}), json!({}), json!({ "autoComplete": true, "autoMergeRetries": 1, "notifyDone": false }));
    let dir = &e.desk.paths.data_dir;
    std::fs::create_dir_all(dir).unwrap();
    let mut p = json!({ "id": "mega", "name": "Mega", "repos": [e.repo], "git": "merge", "claude": { "cwd": e.repo } });
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        p[k] = v;
    }
    std::fs::write(dir.join("projects.json"), json!({ "version": 1, "projects": [p] }).to_string()).unwrap();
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
    let t = task(e, id);
    panic!("задача не дошла: {} {:?} {:?}\n{:#?}", t.status, t.phase_status, t.blocked_reason, t.history.iter().rev().take(8).collect::<Vec<_>>());
}

/// Задача сделала коммит с файлами `files` и сказала «ИТОГ: готово».
async fn done_task(e: &Env, title: &str, files: &[&str]) -> String {
    let d = e.desk.clone();
    let t = engine::create_task(&d, "mega", new_task(title)).await.unwrap();
    engine::move_task(&d, "mega", &t.id, "move_to_running", true).await.unwrap();
    settle().await;
    let wt = PathBuf::from(task(e, &t.id).worktree.unwrap());
    for f in files {
        let p = wt.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("{title}\n")).unwrap();
    }
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", title]);
    let s = task(e, &t.id).session_id.unwrap();
    e.fake.finish_turn(&s, "сделал");
    wait_task(e, &t.id, |t| t.status == "review").await;
    e.fake.finish_turn(&s, "Проверено.\nИТОГ: готово");
    t.id
}

async fn post(e: &Env, path: &str) -> (u16, Value) {
    let app = crate::project_store::routes().with_state(e.desk.clone());
    let req = axum::http::Request::post(path).header("content-type", "application/json").body(axum::body::Body::from("{}")).unwrap();
    let res = app.oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[tokio::test]
async fn self_project_from_install_json() {
    let e = env_p(json!({}));
    // Без install.json — объяснение, проект не создаётся.
    let (status, body) = post(&e, "/api/settings/self-project").await;
    assert_eq!(status, 409);
    assert!(body.to_string().contains("install.json"), "{body}");

    let clone = e._tmp.path().join("slvs-clone");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "claude/desk-rust"]);
    let info = json!({ "repo": clone, "branch": "claude/desk-rust", "commit": "abc", "time": "" });
    std::fs::write(e.desk.paths.data_dir.join(crate::update::INSTALL_FILE), info.to_string()).unwrap();
    let (status, body) = post(&e, "/api/settings/self-project").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["selfProject"]["added"], true);
    let p = body["projects"].as_array().unwrap().iter().find(|p| p["id"] == "slvs").cloned().unwrap();
    assert_eq!(p["name"], "S.L.V.S.");
    assert_eq!(p["repos"][0]["path"], clone.to_string_lossy().as_ref());
    assert_eq!(p["defaultRepo"], "slvs");
    assert_eq!(p["git"], "merge");
    assert_eq!(p["mcpPerTask"], "auto");
    assert_eq!(p["codeGraph"]["enabled"], true);
    assert_eq!(p["pushMerges"], true);
    assert_eq!(p["protectedPaths"], json!(selfproj::HARNESS_PATHS));
    let checks = p["quality"]["checks"].as_array().unwrap();
    let cmd = |i: usize| (checks[i]["command"].as_str().unwrap(), checks[i]["onlyIf"].as_str().unwrap());
    assert_eq!(cmd(0), ("cd desk-rs && cargo clippy --all-targets -q", "desk-rs/**"));
    assert_eq!(cmd(1), ("cd desk-rs && cargo test --workspace", "desk-rs/**"));
    assert_eq!(cmd(2), ("cd workspaCE && yarn typecheck && yarn test && yarn build", "workspaCE/**"));
    // Ворота читают те же проверки.
    let q = super::quality::QualityConfig::for_project(&e.desk, "slvs");
    assert_eq!(q.checks.len(), 3);
    assert_eq!(q.checks[2].only_if, ["workspaCE/**"]);
    // Второй раз — уже есть.
    let (status, _) = post(&e, "/api/settings/self-project").await;
    assert_eq!(status, 409);
}

#[tokio::test]
async fn protected_paths_hold_merge_until_owner_allows() {
    let e = env_p(json!({ "protectedPaths": ["/AGENTS.md", ".claude/**"] }));
    let id = done_task(&e, "харнес", &["AGENTS.md", "desk-rs/x.rs"]).await;
    let t = wait_task(&e, &id, |t| t.phase_status.as_deref() == Some("blocked")).await;
    assert_eq!(t.status, "review");
    assert!(t.blocked_reason.as_deref().unwrap().contains("защищённых путей"), "{:?}", t.blocked_reason);
    assert!(!e.repo.join("AGENTS.md").exists(), "не влита");
    assert_eq!(t.quality.as_ref().unwrap().status, "owner");
    // Владельцу — карточка со списком файлов (срочная — сразу, мимо окна).
    let q = e.desk.board.decisions.open().into_iter().find(|q| matches!(q.target, Target::Protected { .. })).expect("вопрос владельцу");
    assert!(q.urgent && q.text.contains("AGENTS.md") && !q.text.contains("x.rs"), "{}", q.text);
    settle().await;
    assert!(e.desk.approvals.pending().iter().any(|a| a.body().contains("AGENTS.md")), "карточка «Нужны решения»");
    // В промпте агента — строка о защищённых путях.
    let created = e.fake.created.lock().unwrap().iter().find(|c| c.task_key.as_deref() == Some(format!("board:{id}").as_str())).cloned().unwrap();
    assert!(format!("{created:?}").contains("Protected project paths: /AGENTS.md, .claude/**"));

    // Перезапуск панели теряет вопросы из памяти — карточка приходит снова с тем же списком.
    super::decisions::settle_elsewhere(&e.desk, &q.key(), "панель перезапущена");
    super::protected::reask_after_restart(&e.desk);
    let q = e.desk.board.decisions.open().into_iter().find(|q| matches!(q.target, Target::Protected { .. })).expect("вопрос снова");
    assert!(matches!(&q.target, Target::Protected { files, .. } if files == &["AGENTS.md".to_string()]), "{:?}", q.target);

    super::decisions::answer(&e.desk, &q.id, "", Some("allow"), "ui").await.unwrap();
    let done = wait_task(&e, &id, |t| t.status == "done").await;
    assert!(e.repo.join("AGENTS.md").exists(), "разрешено — влита");
    assert_eq!(done.protected_ok, ["AGENTS.md"]);
}

#[tokio::test]
async fn protected_paths_denied_go_back_to_agent() {
    let e = env_p(json!({ "protectedPaths": ".claude/**" }));
    let id = done_task(&e, "скилл", &[".claude/skills/x/SKILL.md"]).await;
    wait_task(&e, &id, |t| t.phase_status.as_deref() == Some("blocked")).await;
    let q = e.desk.board.decisions.open().into_iter().find(|q| matches!(q.target, Target::Protected { .. })).unwrap();
    super::decisions::answer(&e.desk, &q.id, "харнес не трогаем", Some("deny"), "ui").await.unwrap();
    let back = wait_task(&e, &id, |t| t.status == "running").await;
    let msg = e.fake.sent_to(&back.session_id.unwrap()).last().cloned().unwrap();
    assert!(msg.contains(".claude/skills/x/SKILL.md") && msg.contains("харнес не трогаем") && msg.contains("git checkout"), "{msg}");
    assert!(!e.repo.join(".claude").exists());
}

#[tokio::test]
async fn unprotected_projects_merge_as_before() {
    let e = env_p(json!({}));
    let id = done_task(&e, "обычная", &["AGENTS.md"]).await;
    wait_task(&e, &id, |t| t.status == "done").await;
    assert!(e.repo.join("AGENTS.md").exists());
    assert!(e.desk.board.decisions.open().is_empty());
}

/// Голый origin для репозитория доски.
fn with_origin(e: &Env) -> PathBuf {
    let origin = e._tmp.path().join("origin.git");
    git(e._tmp.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&e.repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&e.repo, &["push", "-q", "origin", "main"]);
    origin
}

async fn wait_origin(origin: &Path, want: &str) -> bool {
    for _ in 0..50 {
        settle().await;
        if git(origin, &["rev-parse", "main"]) == want {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn merges_are_pushed_when_setting_on() {
    let e = env_p(json!({ "pushMerges": true }));
    let origin = with_origin(&e);
    let id = done_task(&e, "пуш", &["p.txt"]).await;
    let t = wait_task(&e, &id, |t| t.status == "done").await;
    let head = git(&e.repo, &["rev-parse", "main"]);
    assert!(wait_origin(&origin, &head).await, "слияние в origin");
    let t = wait_task(&e, &t.id, |t| t.history.iter().any(|h| h.kind == "push")).await;
    assert!(t.history.iter().any(|h| h.kind == "push" && h.text.contains("main → origin")));
}

#[tokio::test]
async fn merges_stay_local_when_setting_off() {
    let e = env_p(json!({}));
    let origin = with_origin(&e);
    let before = git(&origin, &["rev-parse", "main"]);
    let id = done_task(&e, "без пуша", &["p.txt"]).await;
    wait_task(&e, &id, |t| t.status == "done").await;
    settle().await;
    assert_eq!(git(&origin, &["rev-parse", "main"]), before);
    assert_ne!(git(&e.repo, &["rev-parse", "main"]), before);
}

/// Слияние в клон установки — проверка обновления сразу: «локальные изменения, не установлены»;
/// сама панель не ставится (обновление — только кнопкой).
#[tokio::test]
async fn merge_into_install_clone_offers_update_without_installing() {
    let e = env_p(json!({}));
    std::fs::create_dir_all(e.repo.join("desk-rs/scripts")).unwrap();
    std::fs::write(e.repo.join(crate::update::SCRIPT), "exit 0\n").unwrap();
    git(&e.repo, &["add", "."]);
    git(&e.repo, &["commit", "-q", "-m", "скрипт"]);
    let origin = with_origin(&e);
    let installed = git(&e.repo, &["rev-parse", "main"]);
    let info = json!({ "repo": e.repo, "branch": "main", "commit": installed, "time": "" });
    std::fs::write(e.desk.paths.data_dir.join(crate::update::INSTALL_FILE), info.to_string()).unwrap();
    let _ = origin;
    let id = done_task(&e, "сама себя", &["desk-rs/y.rs"]).await;
    wait_task(&e, &id, |t| t.status == "done").await;
    let mut st = e.desk.updater.status().await;
    for _ in 0..50 {
        if st.check.local_count > 0 {
            break;
        }
        settle().await;
        st = e.desk.updater.status().await;
    }
    assert!(st.check.available && st.check.local_count >= 1 && st.check.count == 0, "{st:?}");
    assert_eq!(st.state, "idle", "не ставится само");
    assert!(st.can_apply, "{st:?}");
}

#[test]
fn slvs_project_added_by_default_once() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let clone = tmp.path().join("harness");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let mut store = serde_json::json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega" }] });
    // Без install.json (поставлено не из клона) — ничего.
    assert!(!super::selfproj::ensure_default(&data, &mut store));
    assert_eq!(store["projects"].as_array().unwrap().len(), 1);
    std::fs::write(data.join(crate::update::INSTALL_FILE), serde_json::json!({ "repo": clone, "branch": "main", "commit": "abc" }).to_string()).unwrap();
    // Есть клон установки — проект S.L.V.S. добавляется сам и помечается.
    assert!(super::selfproj::ensure_default(&data, &mut store));
    let list = store["projects"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1]["id"], super::selfproj::ID);
    assert_eq!(list[1]["repos"][0]["path"], clone.to_string_lossy().as_ref());
    assert_eq!(store[super::selfproj::DEFAULT_MARK], true);
    // Повторный старт — без изменений; владелец удалил проект — он не возвращается.
    assert!(!super::selfproj::ensure_default(&data, &mut store));
    store["projects"].as_array_mut().unwrap().pop();
    assert!(!super::selfproj::ensure_default(&data, &mut store));
    assert_eq!(store["projects"].as_array().unwrap().len(), 1);
    // Проект с клоном уже был (добавлен вручную) — второй не появляется, только отметка.
    let mut manual = serde_json::json!({ "projects": [{ "id": "mine", "repos": [{ "name": "h", "path": clone }] }] });
    assert!(super::selfproj::ensure_default(&data, &mut manual));
    assert_eq!(manual["projects"].as_array().unwrap().len(), 1);
}
