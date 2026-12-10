use super::*;
use std::process::Command;

/// Шаблон, которым install-linux.sh закрывает запущенную панель (`pkill -f`).
fn install_kill_pattern() -> regex::Regex {
    let script = include_str!("../../../../scripts/install-linux.sh");
    let line = script.lines().find(|l| l.starts_with("running='")).expect("running=… в install-linux.sh");
    regex::Regex::new(line.trim_start_matches("running='").trim_end_matches('\'')).unwrap()
}

#[test]
fn install_kill_pattern_spares_other_processes() {
    let re = install_kill_pattern();
    // Сама панель: AppImage и бинарник в точке монтирования.
    for hit in [
        "/home/u/Applications/SLVS.AppImage",
        "/tmp/.mount_SLVSab12/usr/bin/slvs",
    ] {
        assert!(re.is_match(hit), "должен закрываться: {hit}");
    }
    // Процессы с путём …/slvs в аргументах: сборка, сервер tmux, агенты.
    for miss in [
        "tmux -L desk new-session -d -s x -c /home/u/repos/slvs",
        "cargo build --manifest-path /home/u/repos/slvs/Cargo.toml",
        "/usr/bin/cc -o /home/u/repos/slvs/desk-rs/target/release/slvs",
        "bash desk-rs/scripts/install-linux.sh",
        "claude --add-dir=/home/u/repos/slvs",
    ] {
        assert!(!re.is_match(miss), "не должен закрываться: {miss}");
    }
}

pub(crate) fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, msg: &str) -> String {
    std::fs::write(dir.join(file), msg).unwrap();
    sh(dir, &["add", "-A"]);
    sh(dir, &["commit", "-q", "-m", msg]);
    sh(dir, &["rev-parse", "HEAD"])
}

/// Голый origin, клон-«установка» и рабочая копия разработчика, из которой пушим новое.
pub(crate) struct Repos {
    pub(crate) _tmp: tempfile::TempDir,
    pub(crate) origin: PathBuf,
    pub(crate) clone: PathBuf,
    pub(crate) dev: PathBuf,
    pub(crate) data: PathBuf,
    pub(crate) installed: String,
}

pub(crate) fn repos(script: &str) -> Repos {
    let tmp = tempfile::tempdir().unwrap();
    let origin = tmp.path().join("origin.git");
    let dev = tmp.path().join("dev");
    let clone = tmp.path().join("clone");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    sh(tmp.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    sh(tmp.path(), &["clone", "-q", origin.to_str().unwrap(), dev.to_str().unwrap()]);
    sh(&dev, &["checkout", "-q", "-b", "main"]);
    std::fs::create_dir_all(dev.join("desk-rs/scripts")).unwrap();
    std::fs::write(dev.join(SCRIPT), script).unwrap();
    let installed = commit(&dev, "a.txt", "первый");
    sh(&dev, &["push", "-q", "origin", "main"]);
    sh(tmp.path(), &["clone", "-q", "-b", "main", origin.to_str().unwrap(), clone.to_str().unwrap()]);
    let info = InstallInfo { repo: clone.to_string_lossy().into(), branch: "main".into(), commit: installed.clone(), time: String::new(), app: String::new() };
    std::fs::write(data.join(INSTALL_FILE), serde_json::to_string(&info).unwrap()).unwrap();
    Repos { _tmp: tmp, origin, clone, dev, data, installed }
}

pub(crate) fn push_new(r: &Repos, n: usize) -> String {
    let mut last = String::new();
    for i in 0..n {
        last = commit(&r.dev, "b.txt", &format!("изменение {i}"));
    }
    sh(&r.dev, &["push", "-q", "origin", "main"]);
    last
}

fn updater(r: &Repos) -> Arc<Updater> {
    Updater::new(r.data.clone(), Bus::new(), None)
}

#[tokio::test]
async fn no_install_json_is_silent() {
    let tmp = tempfile::tempdir().unwrap();
    let u = Updater::new(tmp.path().into(), Bus::new(), None);
    assert!(u.check().await.is_none());
    let s = u.status().await;
    assert!(!s.configured && !s.check.available && s.state == "idle");
    assert!(u.apply().await.is_err());
}

#[tokio::test]
async fn clone_without_origin_is_not_an_error() {
    let r = repos("exit 0\n");
    sh(&r.clone, &["remote", "remove", "origin"]);
    let u = updater(&r);
    let c = u.check().await.unwrap();
    assert!(c.no_origin && c.error.is_none() && !c.available, "{c:?}");
    assert!(c.origin_url.is_empty());
    let s = u.status().await;
    assert!(s.check.error.is_none() && !s.can_apply);
    assert!(s.blocked.is_none(), "нет origin — не ошибка и не блокировка: {s:?}");
}

/// Установка из архива: без `origin` «Обновить» ставит локальные коммиты клона (слитые задачи
/// доски) после установленной сборки — без fetch и без сравнения с origin.
#[tokio::test]
async fn local_commit_without_origin_is_available_and_built() {
    let r = repos(OK_SCRIPT);
    sh(&r.clone, &["remote", "remove", "origin"]);
    let u = updater(&r);
    let local = commit(&r.clone, "local.txt", "задача доски");
    let c = u.check().await.unwrap();
    assert!(c.no_origin && c.error.is_none() && c.available, "{c:?}");
    assert_eq!(c.local_count, 1);
    assert_eq!(c.count, 0);
    assert_eq!(c.local_commits[0].subject, "задача доски");
    let s = u.status().await;
    assert!(s.can_apply && s.blocked.is_none(), "{s:?}");
    u.apply().await.unwrap();
    let s = wait_idle(&u).await;
    assert_eq!(s.state, "idle", "{s:?}");
    assert_eq!(s.updated.as_ref().map(|u| u.to.as_str()), Some(local.as_str()), "собран локальный HEAD");
}

/// «Свой репозиторий»: сервер добавляет `origin`, пушит ветку, и проверка дальше идёт из origin.
#[tokio::test]
async fn connect_own_repository_adds_origin_and_pushes() {
    let r = repos(OK_SCRIPT);
    sh(&r.clone, &["remote", "remove", "origin"]);
    let u = updater(&r);
    let head = sh(&r.clone, &["rev-parse", "HEAD"]);
    let url = r.origin.to_string_lossy().into_owned();
    u.connect_origin(&url).await.unwrap();
    assert_eq!(sh(&r.clone, &["remote", "get-url", "origin"]), url);
    assert_eq!(sh(&r.clone, &["rev-parse", "--abbrev-ref", "@{upstream}"]), "origin/main", "ветка следит за origin");
    assert_eq!(sh(&r.origin, &["rev-parse", "main"]), head, "ветка ушла в свой репозиторий");
    let c = u.check().await.unwrap();
    assert!(!c.no_origin && c.error.is_none(), "{c:?}");
    assert_eq!(c.origin_url, url);
    assert_eq!(c.latest, head);

    // Повторное подключение с другим адресом меняет origin (set-url), а не заводит второй.
    let other = r._tmp.path().join("other.git");
    sh(r._tmp.path(), &["init", "-q", "--bare", "-b", "main", other.to_str().unwrap()]);
    let other_url = other.to_string_lossy().into_owned();
    u.connect_origin(&other_url).await.unwrap();
    assert_eq!(sh(&r.clone, &["remote", "get-url", "origin"]), other_url);
    assert_eq!(sh(&other, &["rev-parse", "main"]), head);
    assert_eq!(sh(&r.clone, &["remote"]), "origin", "второго remote нет");
}

/// Ошибка отправки возвращается человеку текстом, а `origin` остаётся — адрес можно поправить.
#[tokio::test]
async fn connect_push_error_keeps_remote_and_explains() {
    let r = repos(OK_SCRIPT);
    sh(&r.clone, &["remote", "remove", "origin"]);
    push_new(&r, 1); // в репозитории уже есть чужие коммиты: push не fast-forward
    let u = updater(&r);
    let url = r.origin.to_string_lossy().into_owned();
    let e = u.connect_origin(&url).await.unwrap_err();
    assert!(e.contains("подключён"), "{e}");
    assert!(e.contains("пустой репозиторий") || e.contains("Нет доступа"), "{e}");
    assert_eq!(sh(&r.clone, &["remote", "get-url", "origin"]), url, "remote остаётся");
    assert!(u.connect_origin("   ").await.unwrap_err().contains("Пустой адрес"));
}

#[tokio::test]
async fn up_to_date_then_available_with_commits() {
    let r = repos("exit 0\n");
    let u = updater(&r);
    let c = u.check().await.unwrap();
    assert!(!c.available && c.error.is_none(), "{c:?}");
    assert_eq!(c.latest, r.installed);
    let latest = push_new(&r, 3);
    let c = u.check().await.unwrap();
    assert!(c.available && c.count == 3, "{c:?}");
    assert_eq!(c.latest, latest);
    assert_eq!(c.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["изменение 2", "изменение 1", "изменение 0"]);
    assert_eq!(c.behind_local, 3);
    assert!(!c.dirty && !c.diverged);
    let s = u.status().await;
    assert!(s.configured && s.can_apply && s.blocked.is_none(), "{s:?}");
}

#[tokio::test]
async fn dirty_blocks_apply_and_diverged_does_not() {
    let r = repos("exit 0\n");
    push_new(&r, 1);
    let u = updater(&r);
    std::fs::write(r.clone.join("a.txt"), "правка").unwrap();
    let c = u.check().await.unwrap();
    assert!(c.available && c.dirty && !c.diverged);
    let s = u.status().await;
    assert!(!s.can_apply && s.blocked.as_deref().unwrap().contains("незакоммиченные"), "{s:?}");
    assert!(u.apply().await.unwrap_err().contains("незакоммиченные"));

    sh(&r.clone, &["checkout", "-q", "a.txt"]);
    commit(&r.clone, "local.txt", "свой коммит");
    let c = u.check().await.unwrap();
    assert!(c.diverged && !c.dirty);
    // Разошлись — не помеха: «Обновить» сольёт merge --no-edit.
    let s = u.status().await;
    assert!(s.blocked.is_none() && s.can_apply, "{s:?}");
}

/// Клон с подписью для коммитов слияния (обновлятор зовёт git без переменных автора).
fn identity(dir: &Path) {
    sh(dir, &["config", "user.name", "t"]);
    sh(dir, &["config", "user.email", "t@t"]);
}

const OK_SCRIPT: &str = "echo \"##SLVS-STAGE 4/6 cargo $(date +%s)\"\nexit 0\n";

#[tokio::test]
async fn local_commits_ahead_are_reported_and_built() {
    let r = repos(OK_SCRIPT);
    let u = updater(&r);
    let local = commit(&r.clone, "local.txt", "задача доски");
    let c = u.check().await.unwrap();
    assert!(c.available && c.count == 0 && c.local_count == 1 && !c.diverged && c.behind_local == 0, "{c:?}");
    assert_eq!(c.local_commits[0].subject, "задача доски");
    assert_eq!(c.head, local);
    u.apply().await.unwrap();
    let s = wait_idle(&u).await;
    assert_eq!(s.state, "idle", "{s:?}");
    assert_eq!(s.updated.as_ref().map(|u| u.to.as_str()), Some(local.as_str()), "собран локальный HEAD");
    assert_eq!(sh(&r.clone, &["rev-parse", "HEAD"]), local);
}

#[tokio::test]
async fn origin_ahead_only_is_not_local() {
    let r = repos(OK_SCRIPT);
    let latest = push_new(&r, 2);
    let c = updater(&r).check().await.unwrap();
    assert!(c.available && c.count == 2 && c.local_count == 0 && !c.diverged, "{c:?}");
    assert_eq!(c.latest, latest);
}

/// Свои коммиты и новое в origin, правки не пересекаются: «Обновить» не трогает клон, а отдаёт
/// план задачи обновления — слияние чистое, вопросов пользователю в задаче нет.
#[tokio::test]
async fn diverged_without_overlap_plans_task_without_questions() {
    let r = repos(OK_SCRIPT);
    identity(&r.clone);
    let latest = push_new(&r, 1);
    let local = commit(&r.clone, "local.txt", "своя правка");
    let u = updater(&r);
    let c = u.check().await.unwrap();
    assert!(c.available && c.diverged && c.count == 1 && c.local_count == 1, "{c:?}");
    let Applied::Task(plan) = u.apply().await.unwrap() else { panic!("ожидалась задача обновления") };
    assert_eq!(plan.preview, MergePreview::Clean);
    assert_eq!(plan.target, latest);
    assert_eq!(sh(&r.clone, &["rev-parse", "HEAD"]), local, "клон не тронут");
    assert_eq!(sh(&r.clone, &["status", "--porcelain"]), "");
    assert!(!r.data.join(LOCK_FILE).exists() && !r.data.join(RUN_FILE).exists(), "сборка не запускалась");
    let (title, description, acceptance) = task_text(&plan);
    assert!(title.starts_with("Обновление до ") && title.contains(&latest[..10]), "{title}");
    assert!(description.contains("без конфликтов") && description.contains(&format!("git merge --no-edit {latest}")), "{description}");
    assert!(!description.contains("Оставить моё") && !description.contains("AskUserQuestion"), "чисто — без вопросов: {description}");
    assert!(description.contains("своя правка") && description.contains("изменение 0"), "{description}");
    assert!(acceptance.contains("merge-коммитом"), "{acceptance}");
}

/// Конфликт в одном и том же месте: клон не тронут, задача велит спросить пользователя
/// «Оставить моё / Взять новое / Совместить так: …».
#[tokio::test]
async fn conflict_plans_task_with_user_question() {
    let r = repos(OK_SCRIPT);
    identity(&r.clone);
    push_new(&r, 1);
    let local = commit(&r.clone, "b.txt", "своя правка того же файла");
    let u = updater(&r);
    let Applied::Task(plan) = u.apply().await.unwrap() else { panic!("ожидалась задача обновления") };
    assert_eq!(plan.preview, MergePreview::Conflicts(vec!["b.txt".into()]));
    assert_eq!(sh(&r.clone, &["rev-parse", "HEAD"]), local, "клон как был");
    assert!(!r.clone.join(".git/MERGE_HEAD").exists());
    assert_eq!(sh(&r.clone, &["status", "--porcelain"]), "");
    let (_, description, _) = task_text(&plan);
    for want in ["конфликты в файлах: b.txt", "AskUserQuestion", "«Оставить моё»", "«Взять новое»", "«Совместить так: …»", "совмести обе стороны", "взаимоисключающие"] {
        assert!(description.contains(want), "нет «{want}»: {description}");
    }
}

#[test]
fn update_task_states() {
    assert_eq!(task_state("running", None, false), "running");
    assert_eq!(task_state("review", Some("running"), false), "running");
    assert_eq!(task_state("running", Some("blocked"), false), "blocked");
    assert_eq!(task_state("done", None, true), "merged");
    assert_eq!(task_state("done", None, false), "cancelled");
}

/// Влитая задача обновления: ветка клона уже содержит origin — «Установить» собирает её HEAD
/// (без слияния) и забывает запись о задаче.
#[tokio::test]
async fn merged_update_task_is_installed_by_button() {
    let r = repos(OK_SCRIPT);
    identity(&r.clone);
    let latest = push_new(&r, 1);
    commit(&r.clone, "local.txt", "своя правка");
    let u = updater(&r);
    u.check().await.unwrap();
    let rec = UpdateTaskRecord { project: "slvs".into(), task: "t1".into(), target: latest.clone(), from: r.installed.clone(), created: 0 };
    u.set_update_task(Some(&rec));
    assert_eq!(u.update_task(), Some(rec));
    // Слияние задачи в ветку клона (это делает доска после гейтов).
    sh(&r.clone, &["merge", "--no-edit", "-q", "origin/main"]);
    let merged = sh(&r.clone, &["rev-parse", "HEAD"]);
    let c = u.check().await.unwrap();
    assert!(c.available && !c.diverged && c.behind_local == 0, "{c:?}");
    assert!(matches!(u.apply().await.unwrap(), Applied::Build));
    assert!(u.update_task().is_none(), "запись задачи снята");
    let s = wait_idle(&u).await;
    assert_eq!(s.state, "idle", "{s:?}");
    assert_eq!(s.updated.as_ref().map(|u| u.to.as_str()), Some(merged.as_str()));
}

/// Ворота сборки: настоящий install-linux.sh с поддельными yarn/cargo. Сборка не прошла — скрипт
/// выходит до этапа «перезапуск»: прежнее приложение не закрывается, install.json не переписан.
#[cfg(unix)]
#[test]
fn install_script_keeps_old_app_on_build_failure() {
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-linux.sh");
    for failing in ["yarn", "cargo"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("clone");
        std::fs::create_dir_all(root.join("desk-rs/scripts")).unwrap();
        std::fs::create_dir_all(root.join("desk-rs/crates/desk-app")).unwrap();
        std::fs::create_dir_all(root.join("workspaCE")).unwrap();
        std::fs::copy(&real, root.join(SCRIPT)).unwrap();
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let marker = tmp.path().join("closed");
        let tool = |name: &str, body: &str| {
            let p = bin.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let yarn = if failing == "yarn" { "[ \"$1\" = build ] && { echo 'error TS2322' >&2; exit 2; }; exit 0" } else { "exit 0" };
        tool("yarn", yarn);
        tool("cargo", "echo 'error[E0308]: mismatched types' >&2; exit 101");
        tool("npx", "echo 'npx: сборка упала' >&2; exit 1");
        // Закрыть приложение или поставить новое — только после сборки: здесь до этого не доходит.
        for t in ["pgrep", "pkill", "curl", "nohup", "install"] {
            tool(t, &format!("echo {t} >> '{}'; exit 0", marker.display()));
        }
        let data = tmp.path().join("data");
        let out = Command::new("bash")
            .arg(root.join(SCRIPT))
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", tmp.path())
            .env("DESK_DATA_DIR", &data)
            .output()
            .unwrap();
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!out.status.success(), "{failing}: {log}");
        assert!(!log.contains("##SLVS-STAGE 6/6") && !log.contains("##SLVS-STAGE 5/6"), "{failing}: {log}");
        assert!(!marker.exists(), "{failing}: прежнее приложение не трогали: {:?}", std::fs::read_to_string(&marker));
        assert!(!data.join(INSTALL_FILE).exists(), "{failing}: install.json не переписан");
        let p = parse_log(&log);
        assert_eq!(p.stages.last().map(|s| s.0.as_str()), Some(if failing == "yarn" { "web" } else { "cargo" }), "{log}");
    }
}

/// Откат: установка оставляет прежнюю сборку (`<AppImage>.prev`, `install.prev.json`), а
/// `install-linux.sh --rollback` меняет их местами с текущей. Настоящий скрипт, поддельные pgrep/nohup.
#[cfg(target_os = "linux")]
#[test]
fn install_keeps_previous_build_and_rollback_swaps() {
    use std::os::unix::fs::PermissionsExt;
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-linux.sh");
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("clone");
    std::fs::create_dir_all(root.join("desk-rs/scripts")).unwrap();
    std::fs::copy(&real, root.join(SCRIPT)).unwrap();
    let icons = root.join("desk-rs/crates/desk-app/icons");
    std::fs::create_dir_all(&icons).unwrap();
    for size in [32, 48, 64, 128, 256] {
        std::fs::write(icons.join(format!("{size}x{size}.png")), "png").unwrap();
    }
    std::fs::write(icons.join("icon.png"), "png").unwrap();
    std::fs::create_dir_all(root.join("workspaCE/build")).unwrap();
    std::fs::write(root.join("workspaCE/build/icon.svg"), "svg").unwrap();
    sh(&root, &["init", "-q", "-b", "main"]);
    sh(&root, &["add", "-A"]);
    sh(&root, &["commit", "-q", "-m", "новая"]);
    let new_commit = sh(&root, &["rev-parse", "HEAD"]);
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, body) in [("pgrep", "exit 1"), ("pkill", "exit 0"), ("curl", "exit 0"), ("nohup", "exit 0"), ("update-desktop-database", "exit 0"), ("gtk-update-icon-cache", "exit 0"), ("kbuildsycoca6", "exit 0")] {
        let p = bin.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let target_dir = tmp.path().join("target");
    std::fs::create_dir_all(target_dir.join("release/bundle/appimage")).unwrap();
    std::fs::write(target_dir.join("release/bundle/appimage/SLVS_1.0_amd64.AppImage"), "new").unwrap();
    let app = tmp.path().join("Applications/SLVS.AppImage");
    std::fs::create_dir_all(app.parent().unwrap()).unwrap();
    std::fs::write(&app, "old").unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let old = InstallInfo { repo: root.to_string_lossy().into(), branch: "main".into(), commit: "0ld0000000".into(), time: "t0".into(), app: String::new() };
    std::fs::write(data.join(INSTALL_FILE), serde_json::to_string(&old).unwrap()).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("bash")
            .arg(root.join(SCRIPT))
            .args(args)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", tmp.path())
            .env("CARGO_TARGET_DIR", &target_dir)
            .env("DESK_DATA_DIR", &data)
            .output()
            .unwrap();
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{args:?}: {log}");
    };
    let read = |p: &Path| std::fs::read_to_string(p).unwrap();
    let info = |name: &str| serde_json::from_str::<InstallInfo>(&read(&data.join(name))).unwrap();
    let prev_app = PathBuf::from(format!("{}.prev", app.display()));

    run(&["--no-build"]);
    assert_eq!(read(&app), "new");
    assert_eq!(read(&prev_app), "old", "прежняя сборка оставлена");
    assert_eq!(info(INSTALL_FILE).commit, new_commit);
    assert_eq!(info(INSTALL_FILE).app, app.to_string_lossy());
    assert_eq!(info(PREV_INSTALL_FILE).commit, "0ld0000000");
    let u = Updater::new(data.clone(), Bus::new(), None);
    assert_eq!(u.rollback_info(&info(INSTALL_FILE)).map(|r| r.commit), Some("0ld0000000".into()));

    run(&["--rollback"]);
    assert_eq!(read(&app), "old", "вернулась прежняя сборка");
    assert_eq!(read(&prev_app), "new", "новая — на месте прежней (повторный откат вернёт её)");
    assert_eq!(info(INSTALL_FILE).commit, "0ld0000000");
    assert_eq!(info(PREV_INSTALL_FILE).commit, new_commit);
}

#[tokio::test]
async fn fetch_failure_is_reported() {
    let r = repos("exit 0\n");
    sh(&r.clone, &["remote", "set-url", "origin", "/nonexistent/repo.git"]);
    let c = updater(&r).check().await.unwrap();
    assert!(c.error.as_deref().unwrap().contains("git fetch"), "{c:?}");
    assert!(!c.available);
    // Клона нет вовсе — тоже ошибка, не паника.
    let c = check_repo(Path::new("/nonexistent/clone"), "main", "abc", Lang::Ru).await;
    assert!(c.error.is_some() && !c.available);
}

async fn wait_idle(u: &Updater) -> UpdateStatus {
    for _ in 0..200 {
        let s = u.status().await;
        if s.state == "idle" || s.state == "failed" {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("обновление не закончилось: {:?}", u.status().await);
}

#[tokio::test]
async fn apply_runs_script_detached_and_records_history() {
    let script = "echo \"##SLVS-STAGE 4/6 cargo $(date +%s)\"\necho '   Compiling a v1'\necho '   Compiling b v1'\nsleep 0.6\necho \"##SLVS-STAGE 6/6 restart $(date +%s)\"\nexit 0\n";
    let r = repos(script);
    let latest = push_new(&r, 2);
    let u = updater(&r);
    u.apply().await.unwrap();
    // Второе обновление, пока идёт первое, — отказ.
    assert_eq!(u.apply().await.unwrap_err(), "Обновление уже идёт");
    let mut seen_building = false;
    // До 10 с: под нагрузкой (load ~30) скрипт обновления стартует дольше двух секунд.
    for _ in 0..500 {
        let s = u.status().await;
        if s.state == "building" || s.state == "restarting" {
            seen_building = true;
            assert!(s.stage.is_some() && s.elapsed_sec.is_some());
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(seen_building);
    let s = wait_idle(&u).await;
    assert_eq!(s.state, "idle", "{s:?}");
    assert_eq!(s.updated.as_ref().map(|u| u.to.as_str()), Some(latest.as_str()));
    assert_eq!(sh(&r.clone, &["rev-parse", "HEAD"]), latest, "клон подтянут fast-forward");
    let h: History = u.read_json(HISTORY_FILE).unwrap();
    assert_eq!(h.crates, 2);
    assert!(!r.data.join(LOCK_FILE).exists(), "замок снят");
    assert!(!r.data.join(RUN_FILE).exists());
}

#[tokio::test]
async fn concurrent_apply_starts_one_install() {
    // Скрипт отмечает каждый свой запуск рядом с клоном.
    let r = repos("echo run >> ../runs.txt\nsleep 0.3\nexit 0\n");
    let latest = push_new(&r, 1);
    let u = updater(&r);
    let (a, b, c) = tokio::join!(u.apply(), u.apply(), u.apply());
    let results = [a, b, c];
    assert_eq!(results.iter().filter(|x| x.is_ok()).count(), 1, "{results:?}");
    assert!(results.iter().filter_map(|x| x.as_ref().err()).all(|e| e == ALREADY), "{results:?}");
    let s = wait_idle(&u).await;
    assert_eq!(s.state, "idle", "{s:?}");
    assert_eq!(s.updated.map(|x| x.to), Some(latest));
    let runs = std::fs::read_to_string(r.clone.parent().unwrap().join("runs.txt")).unwrap();
    assert_eq!(runs.lines().count(), 1, "скрипт установки запущен один раз");
}

#[tokio::test]
async fn failed_script_reports_error_and_log() {
    let r = repos("echo \"##SLVS-STAGE 2/6 yarn $(date +%s)\"\necho 'yarn: команда не найдена' >&2\nexit 3\n");
    push_new(&r, 1);
    let u = updater(&r);
    u.apply().await.unwrap();
    let s = wait_idle(&u).await;
    assert_eq!(s.state, "failed");
    assert!(s.run_error.as_deref().unwrap().contains("кодом 3"), "{s:?}");
    assert!(s.log_tail.iter().any(|l| l.contains("команда не найдена")), "{:?}", s.log_tail);
    assert!(s.log_path.unwrap().contains("/logs/update-"));
    assert!(s.can_apply, "после ошибки можно повторить");
    assert!(!r.data.join(LOCK_FILE).exists());
}

#[test]
fn stale_lock_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let u = Updater::new(tmp.path().into(), Bus::new(), None);
    std::fs::write(tmp.path().join(LOCK_FILE), "999999999").unwrap();
    assert!(u.lock_holder().is_none());
    u.acquire_lock().unwrap();
    assert_eq!(u.lock_holder(), Some(std::process::id() as i32));
    assert!(u.acquire_lock().is_err());
    u.release_lock();
}

#[test]
fn log_parsing_and_progress() {
    let log = "##SLVS-STAGE 2/6 yarn 100\nyarn ok\n##SLVS-STAGE 3/6 web 110\n   Compiling not-counted\n##SLVS-STAGE 4/6 cargo 130\n   Compiling a v1\n   Compiling b v1\n";
    let p = parse_log(log);
    assert_eq!(p.stages.len(), 3);
    assert_eq!(p.compiled, 2);
    assert!(p.exit.is_none());
    let (prog, stage, eta) = estimate(&p, false, 90, 140, &History::default(), 10, Lang::Ru);
    assert_eq!(stage.label, "Сборка Rust: 2/10");
    assert_eq!((stage.index, stage.total), (4, 6));
    assert!(prog > 0.15 && prog < 0.5, "{prog}");
    assert!(eta.is_some());
    // Больше собранного — дальше по полосе.
    let more = parse_log(&format!("{log}   Compiling c\n   Compiling d\n"));
    assert!(estimate(&more, false, 90, 140, &History::default(), 10, Lang::Ru).0 > prog);
    let done = parse_log(&format!("{log}    Finished `release`\n    Bundling S.AppImage\n##SLVS-STAGE 6/6 restart 300\n##SLVS-EXIT 0 305\n"));
    assert!(done.bundling && done.finished && done.exit == Some((0, 305)));
    let d = stage_durations(&done, 90, Some(100));
    assert_eq!(d["pull"], 10.0);
    assert_eq!(d["cargo"], 170.0);
    assert_eq!(d["restart"], 5.0);
    // С историей «осталось» — по прошлым длительностям этапов.
    let hist = History {
        stages: STAGES.iter().map(|s| (s.0.to_string(), 60.0)).collect(),
        crates: 4,
        total: 360.0,
        updated: None,
    };
    let (_, _, eta) = estimate(&p, false, 90, 130, &hist, 4, Lang::Ru);
    // cargo: половина крейтов (×0,95) → осталось 31,5 с этапа + install + restart (120 с).
    assert_eq!(eta, Some(152));
    let (_, st, _) = estimate(&p, true, 90, 95, &hist, 4, Lang::Ru);
    assert_eq!(st.key, "pull");
}

#[test]
fn env_for_build_drops_appimage_and_extends_path() {
    let vars = vec![
        ("APPDIR".to_string(), "/tmp/.mount_SLVSab".to_string()),
        ("APPIMAGE".into(), "/home/u/Applications/SLVS.AppImage".into()),
        ("LD_LIBRARY_PATH".into(), "/tmp/.mount_SLVSab/usr/lib".into()),
        ("PATH".into(), "/tmp/.mount_SLVSab/usr/bin:/usr/bin".into()),
        ("XDG_DATA_DIRS".into(), "/tmp/.mount_SLVSab/usr/share:/usr/share".into()),
        ("GSETTINGS_SCHEMA_DIR".into(), "/tmp/.mount_SLVSab/usr/share/glib-2.0/schemas".into()),
        ("DISPLAY".into(), ":0".into()),
        ("DESK_DATA_DIR".into(), "/d".into()),
        ("WEBKIT_DISABLE_DMABUF_RENDERER".into(), "1".into()),
        ("WEBKIT_DISABLE_COMPOSITING_MODE".into(), "1".into()),
    ];
    let env: HashMap<String, String> = build_env(vars, Some("/home/u/.nvm/bin:/usr/bin"), Path::new("/home/u")).into_iter().collect();
    for k in crate::render_mode::VARS {
        assert!(!env.contains_key(k), "{k}: режим отрисовки решает новое окно");
    }
    assert_eq!(env["PATH"], "/home/u/.nvm/bin:/usr/bin:/home/u/.cargo/bin:/home/u/.local/bin:/usr/local/bin:/bin");
    assert_eq!(env["XDG_DATA_DIRS"], "/usr/share");
    assert_eq!(env["DISPLAY"], ":0");
    assert_eq!(env["DESK_DATA_DIR"], "/d");
    for k in ["APPDIR", "APPIMAGE", "LD_LIBRARY_PATH", "GSETTINGS_SCHEMA_DIR"] {
        assert!(!env.contains_key(k), "{k}");
    }
}

#[test]
fn login_env_parsed_and_applied() {
    let out = "motd\n__SLVS_ENV__ PATH=/home/u/.cargo/bin:/usr/bin\n__SLVS_ENV__ RUSTUP_HOME=/mnt/okna/rustup\n__SLVS_ENV__ CARGO_HOME=\n__SLVS_ENV__ SECRET=x\n";
    let login = parse_login_env(out);
    assert_eq!(login, vec![("PATH".into(), "/home/u/.cargo/bin:/usr/bin".into()), ("RUSTUP_HOME".into(), "/mnt/okna/rustup".into())]);
    let env = with_login_vars(vec![("RUSTUP_HOME".into(), "/old".into()), ("PATH".into(), "/usr/bin".into())], &login);
    let env: HashMap<String, String> = env.into_iter().collect();
    assert_eq!(env["RUSTUP_HOME"], "/mnt/okna/rustup");
    assert_eq!(env["PATH"], "/usr/bin");
}

#[tokio::test]
async fn login_env_from_real_shell() {
    let env = vec![("SHELL".to_string(), "/bin/bash".to_string()), ("HOME".into(), std::env::temp_dir().to_string_lossy().into_owned()), ("PATH".into(), "/usr/bin:/bin".into()), ("RUSTUP_HOME".into(), "/r".into())];
    let login = login_shell_env(&env).await;
    assert!(login.contains(&("RUSTUP_HOME".to_string(), "/r".to_string())), "{login:?}");
    assert!(login.iter().any(|(k, _)| k == "PATH"));
}

#[test]
fn pid_checks() {
    assert!(pid_alive(std::process::id() as i32));
    assert!(!pid_alive(0) && !pid_alive(999_999_999));
}
