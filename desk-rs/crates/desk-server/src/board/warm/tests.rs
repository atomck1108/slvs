use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::json;

use super::node::lock_same;
use super::*;

fn git(dir: &Path, args: &[&str]) {
    let st = desk_claude::command::std_command("git").args(args).current_dir(dir).output().unwrap();
    assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
}

fn repo_with(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (f, body) in files {
        let p = d.path().join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["-c", "user.email=t@t", "-c", "user.name=t", "add", "-A"]);
    git(d.path(), &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "init"]);
    d
}

#[test]
fn settings_from_entry() {
    assert_eq!(WarmSettings::from_entry(&json!({})), WarmSettings::default());
    let s = WarmSettings::from_entry(&json!({ "warmBuild": "off", "prepareCommands": ["yarn install --offline", " "], "prepareTimeoutSecs": 5, "warmCacheMaxGb": 1.5 }));
    assert!(!s.auto);
    assert_eq!(s.prepare, vec!["yarn install --offline"]);
    assert_eq!(s.prepare_timeout, Duration::from_secs(10));
    assert_eq!(s.cache_max_bytes, 3 << 29);
}

#[test]
fn detects_kinds() {
    let r = repo_with(&[("desk-rs/Cargo.toml", "[workspace]"), ("web/package.json", "{}"), ("project.godot", ""), ("node_modules/x/package.json", "{}")]);
    let kinds: Vec<(Kind, String)> = detect(r.path()).into_iter().map(|u| (u.kind, u.dir.to_string_lossy().into_owned())).collect();
    assert_eq!(kinds, vec![(Kind::Godot, "".into()), (Kind::Rust, "desk-rs".into()), (Kind::Node, "web".into())]);
    // Крейт корневого workspace — не отдельная сборка.
    let r = repo_with(&[("Cargo.toml", "[workspace]"), ("crates/Cargo.toml", "")]);
    assert_eq!(detect(r.path()).len(), 1);
}

/// Файлы под `dir`, в которых встречается `needle`.
fn files_mentioning(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_mentioning(&p, needle));
        } else if std::fs::read(&p).is_ok_and(|b| String::from_utf8_lossy(&b).contains(needle)) {
            out.push(p);
        }
    }
    out
}

#[tokio::test]
async fn seeded_target_drops_units_of_repo_crates() {
    let r = repo_with(&[
        ("desk-rs/Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
        ("desk-rs/crates/desk-claude/Cargo.toml", "[package]\nname = \"desk-claude\"\nversion = \"0.1.0\"\n\n[dependencies]\nname = \"not-a-package\"\n"),
        ("desk-rs/crates/desk-server/Cargo.toml", "[package]\nversion = \"0.1.0\"\nname = 'desk-server'\n"),
        (".gitignore", "target\n"),
    ]);
    // Исходный target (основное дерево или база из прошлой задачи): тест desk-claude с вшитым путём
    // к fake-claude исходного каталога. Обе раскладки cargo: новая и прежняя.
    let t = r.path().join("desk-rs/target/debug");
    let foreign = r.path().join("desk-rs/target/debug/fake-claude").to_string_lossy().into_owned();
    let (h1, h2, h3) = ("0123456789abcdef", "fedcba9876543210", "00112233445566aa");
    for (f, body) in [
        (format!("build/desk-claude/{h1}/out/cli-{h1}"), foreign.as_str()),
        (format!("build/desk-claude/{h1}/fingerprint/test-integration-test-cli.json"), "{}"),
        (format!("build/desk-server/{h3}/out/libdesk_server-{h3}.rlib"), foreign.as_str()),
        (format!("build/serde/{h2}/out/libserde-{h2}.rlib"), "rlib"),
        (format!(".fingerprint/desk-claude-{h1}/test-integration-test-cli"), "fp"),
        (format!("deps/cli-{h1}"), foreign.as_str()),
        (format!("deps/cli-{h1}.d"), foreign.as_str()),
        (format!("build/desk-claude-{h3}/out/x"), foreign.as_str()),
        (format!(".fingerprint/serde-{h2}/lib-serde"), "fp"),
        (format!("deps/libserde-{h2}.rlib"), "rlib"),
    ] {
        std::fs::create_dir_all(t.join(&f).parent().unwrap()).unwrap();
        std::fs::write(t.join(&f), body).unwrap();
    }
    let data = tempfile::tempdir().unwrap();
    let wt = r.path().join(".slvs/worktrees/9-z");
    git(r.path(), &["worktree", "add", "-q", "-b", "task/9-z", &wt.to_string_lossy(), "main"]);
    let cache = repo_cache(data.path(), "p", "repo");
    let s = WarmSettings::default();
    let p = plan(r.path(), &wt, &cache, &s, None, None);
    assert_eq!(p.local_crates, vec!["desk-claude".to_string(), "desk-server".to_string()]);
    let notes = execute(&p, &wt, &cache, &s).await;
    let dst = cache.join("tasks/9-z/target/debug");
    assert!(notes.iter().any(|n| n.contains("убрано сборок")), "{notes:?}");
    // Ни одного артефакта с путём исходного каталога: cargo соберёт их заново с путями задачи.
    assert_eq!(files_mentioning(&dst, &foreign), Vec::<PathBuf>::new());
    assert!(!dst.join("build/desk-claude").exists() && !dst.join(format!(".fingerprint/desk-claude-{h1}")).exists());
    // Зависимости из реестра остаются тёплыми.
    assert!(dst.join(format!("build/serde/{h2}/out/libserde-{h2}.rlib")).exists());
    assert!(dst.join(format!(".fingerprint/serde-{h2}/lib-serde")).exists() && dst.join(format!("deps/libserde-{h2}.rlib")).exists());
    // Исходный target не тронут.
    assert!(t.join(format!("build/desk-claude/{h1}/out/cli-{h1}")).exists());
}

#[tokio::test]
async fn rust_target_seeded_and_promoted_to_base() {
    let r = repo_with(&[("Cargo.toml", "[package]"), (".gitignore", "target\n")]);
    std::fs::create_dir_all(r.path().join("target/debug/deps")).unwrap();
    std::fs::create_dir_all(r.path().join("target/debug/incremental/x")).unwrap();
    std::fs::write(r.path().join("target/debug/deps/libfoo.rlib"), "rlib").unwrap();
    std::fs::write(r.path().join("target/debug/incremental/x/big"), "inc").unwrap();
    std::fs::write(r.path().join("target/CACHEDIR.TAG"), "tag").unwrap();
    let data = tempfile::tempdir().unwrap();
    let wt = r.path().join(".slvs/worktrees/7-x");
    git(r.path(), &["worktree", "add", "-q", "-b", "task/7-x", &wt.to_string_lossy(), "main"]);
    let cache = repo_cache(data.path(), "p", "repo");
    let s = WarmSettings::default();
    let p = plan(r.path(), &wt, &cache, &s, None, None);
    let dst = cache.join("tasks/7-x/target");
    assert_eq!(p.env, vec![("CARGO_TARGET_DIR".to_string(), dst.to_string_lossy().into_owned())]);
    execute(&p, &wt, &cache, &s).await;
    assert_eq!(std::fs::read_to_string(dst.join("debug/deps/libfoo.rlib")).unwrap(), "rlib");
    assert!(!dst.join("debug/incremental").exists(), "incremental не копируется");
    assert!(dst.join("CACHEDIR.TAG").exists());
    // Своя копия: правка в задаче не трогает основное дерево (параллельные задачи не мешают друг другу).
    std::fs::write(dst.join("debug/deps/libfoo.rlib"), "changed").unwrap();
    assert_eq!(std::fs::read_to_string(r.path().join("target/debug/deps/libfoo.rlib")).unwrap(), "rlib");
    // Второй запуск ничего не копирует заново.
    let again = execute(&p, &wt, &cache, &s).await;
    assert!(again.is_empty(), "{again:?}");
    // Владелец задал CARGO_TARGET_DIR — остаётся его.
    let p2 = plan(r.path(), &wt, &cache, &s, Some("/srv/t"), None);
    assert!(p2.env.is_empty() && p2.target_seed.is_none());
    // warmBuild: off — как раньше.
    assert_eq!(plan(r.path(), &wt, &cache, &WarmSettings { auto: false, ..s.clone() }, None, None), Plan::default());
    // worktree убран: target задачи → база; следующая задача сеется из базы, если она новее.
    on_worktree_removed(data.path(), "p", "repo", &wt, &CacheKeep::default());
    assert!(!cache.join("tasks/7-x").exists());
    assert_eq!(std::fs::read_to_string(cache.join("base/debug/deps/libfoo.rlib")).unwrap(), "changed");
    std::fs::remove_dir_all(r.path().join("target")).unwrap();
    let p3 = plan(r.path(), &r.path().join(".slvs/worktrees/8-y"), &cache, &s, None, None);
    assert_eq!(p3.target_seed.unwrap().0, cache.join("base"));
}

#[tokio::test]
async fn node_and_godot_copied_only_when_ignored() {
    let r = repo_with(&[("web/package.json", "{}"), ("web/.gitignore", "node_modules\n"), ("game/project.godot", "")]);
    std::fs::create_dir_all(r.path().join("web/node_modules/left-pad")).unwrap();
    std::fs::write(r.path().join("web/node_modules/left-pad/index.js"), "x").unwrap();
    std::fs::create_dir_all(r.path().join("game/.godot/imported")).unwrap();
    let wt = r.path().join(".slvs/worktrees/1-a");
    git(r.path(), &["worktree", "add", "-q", "-b", "task/1-a", &wt.to_string_lossy(), "main"]);
    let data = tempfile::tempdir().unwrap();
    let cache = repo_cache(data.path(), "p", "r");
    let s = WarmSettings::default();
    let p = plan(r.path(), &wt, &cache, &s, None, None);
    assert!(p.env.is_empty());
    let notes = execute(&p, &wt, &cache, &s).await;
    assert!(wt.join("web/node_modules/left-pad/index.js").exists(), "{notes:?}");
    // `.godot` git не игнорирует — не копируется (иначе агент закоммитит кэш).
    assert!(!wt.join("game/.godot").exists());
    assert!(notes.iter().any(|n| n.contains("git не игнорирует")), "{notes:?}");
    assert!(super::super::gitops::dirty(&wt).await.is_empty());
}

#[tokio::test]
async fn prepare_commands_run_once_with_env_and_timeout() {
    let wt = tempfile::tempdir().unwrap();
    let tc = wt.path().join("cache");
    let s = WarmSettings { prepare: vec!["echo $WARM_X >> out.txt".into()], ..WarmSettings::default() };
    let n = run_prepare(wt.path(), &tc, &s, &[("WARM_X".into(), "42".into())]).await;
    assert!(n[0].contains("ок"), "{n:?}");
    assert!(run_prepare(wt.path(), &tc, &s, &[]).await.is_empty(), "второй раз не запускается");
    assert_eq!(std::fs::read_to_string(wt.path().join("out.txt")).unwrap().trim(), "42");
    let tc2 = wt.path().join("cache2");
    let slow = WarmSettings { prepare: vec!["sleep 30".into()], prepare_timeout: Duration::from_millis(300), ..WarmSettings::default() };
    let n = run_prepare(wt.path(), &tc2, &slow, &[]).await;
    assert!(n[0].contains("таймаут"), "{n:?}");
}

/// Копия задачи в кэше: `n` байт, давность — `age_h` часов назад.
fn copy_of(root: &Path, dir: &str, n: usize, age_h: u64) {
    let p = root.join(dir);
    std::fs::create_dir_all(p.join("target/debug/deps")).unwrap();
    std::fs::write(p.join("target/debug/deps/f"), vec![0u8; n]).unwrap();
    let t = SystemTime::now() - Duration::from_secs(age_h * 3600);
    for x in [p.clone(), p.join("target"), p.join("target/debug"), p.join("target/debug/deps")] {
        std::fs::File::open(&x).unwrap().set_modified(t).unwrap();
    }
}

fn key(p: &str, n: &str) -> (String, String) {
    (p.to_string(), n.to_string())
}

#[test]
fn cap_removes_oldest_inactive_keeps_active_and_base() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    copy_of(root, "p/r/tasks/running", 3000, 100);
    copy_of(root, "p/r/tasks/review", 3000, 90);
    copy_of(root, "p/r/tasks/done-old", 3000, 50);
    copy_of(root, "p/r/tasks/done-new", 3000, 1);
    copy_of(root, "p/r/tasks/orphan", 3000, 2);
    copy_of(root, "p/r/base", 3000, 200);
    copy_of(root, "gone/r/base", 3000, 3);
    copy_of(root, "q/r/tasks/q-done", 3000, 70);
    let keep = CacheKeep {
        active: [key("p", "running"), key("p", "review")].into(),
        known: [key("p", "done-old"), key("p", "done-new"), key("q", "q-done")].into(),
        projects: ["p".to_string(), "q".to_string()].into(),
    };
    let all = dir_size(root);
    // Сначала сироты (задачи нет, проекта нет), потом самая старая неактивная — по всем проектам.
    let r = enforce_cache_cap(root, None, all - 4 * 3000 + 1, &keep);
    assert!(!root.join("p/r/tasks/orphan").exists() && !root.join("gone/r/base").exists());
    assert!(!root.join("q/r/tasks/q-done").exists() && !root.join("p/r/tasks/done-old").exists());
    assert!(root.join("p/r/tasks/done-new").exists(), "{r:?}");
    assert_eq!(r.removed.len(), 4);
    assert!(r.after < r.before && !r.over);
    // Потолок недостижим: остаются только активные и база проекта.
    let r = enforce_cache_cap(root, None, 100, &keep);
    assert!(!root.join("p/r/tasks/done-new").exists());
    for p in ["p/r/tasks/running", "p/r/tasks/review", "p/r/base"] {
        assert!(root.join(p).join("target/debug/deps/f").exists() || root.join(p).join("target").exists(), "{p} остаётся");
    }
    assert!(root.join("p/r/base/target/debug/deps/f").exists());
    assert!(r.over);
    // Только один проект: чужие не трогаются.
    copy_of(root, "q/r/tasks/q-done", 3000, 70);
    copy_of(root, "p/r/tasks/done-new", 3000, 1);
    enforce_cache_cap(root, Some("p"), 0, &keep);
    assert!(root.join("q/r/tasks/q-done").exists() && !root.join("p/r/tasks/done-new").exists());
}

#[test]
fn cancelled_task_target_dropped() {
    let d = tempfile::tempdir().unwrap();
    copy_of(d.path(), "p/r/tasks/t1", 100, 0);
    std::fs::write(d.path().join("p/r/tasks/t1/prepared"), "ok").unwrap();
    assert!(drop_target(&d.path().join("p/r/tasks/t1/target")));
    assert!(!d.path().join("p/r/tasks/t1/target").exists());
    assert!(d.path().join("p/r/tasks/t1/prepared").exists(), "пометка подготовки остаётся");
    assert!(!drop_target(&d.path().join("p/r/tasks/t1/target")));
}

#[cfg(unix)]
#[test]
fn reflink_detection_with_fake_cp() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let mk = |name: &str, body: &str| {
        let p = d.path().join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    };
    // Подделка запоминает аргументы: проверка просит именно --reflink=always.
    let ok = mk("cp-ok", &format!("echo \"$@\" > {}/args; exit 0", d.path().display()));
    let no = mk("cp-no", "echo 'Operation not supported' >&2; exit 1");
    let dir = d.path().join("cache");
    assert_eq!(reflink_supported(&ok, &dir), Some(true));
    assert!(std::fs::read_to_string(d.path().join("args")).unwrap().starts_with("--reflink=always "));
    assert_eq!(reflink_supported(&no, &dir), Some(false));
    assert_eq!(reflink_supported("/nonexistent/cp", &dir), Some(false));
    // Пробные файлы убраны.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    // Папку не создать — не знаем.
    std::fs::write(d.path().join("file"), "x").unwrap();
    assert_eq!(reflink_supported(&ok, &d.path().join("file/sub")), None);
}

#[test]
fn node_way_choice() {
    let yarn = Some(vec!["yarn".to_string(), "install".into()]);
    let pnpm = Some(vec!["pnpm".to_string(), "install".into()]);
    let gb = 1u64 << 30;
    // reflink — копия всегда.
    assert_eq!(node_way(true, 5 * gb, gb, yarn.clone(), true), NodeWay::Copy);
    // Без reflink копия быстрее установки yarn/npm (замер) — пока влезает.
    assert_eq!(node_way(false, gb / 2, gb, yarn.clone(), true), NodeWay::Copy);
    // Не влезает — установка из кэша, если lock-файл тот же; иначе ничего.
    assert_eq!(node_way(false, 2 * gb, gb, yarn.clone(), true), NodeWay::Install(yarn.clone().unwrap()));
    assert_eq!(node_way(false, 2 * gb, gb, yarn.clone(), false), NodeWay::Skip);
    assert_eq!(node_way(false, 2 * gb, gb, None, true), NodeWay::Skip);
    // pnpm — жёсткие ссылки из хранилища: установка и без нехватки места.
    assert_eq!(node_way(false, gb / 2, gb, pnpm.clone(), true), NodeWay::Install(vec!["pnpm".to_string(), "install".into()]));
    let r = repo_with(&[("web/package.json", "{}"), ("web/yarn.lock", "# lock"), ("api/package.json", "{}"), ("api/package-lock.json", "{}")]);
    assert_eq!(offline_install(&r.path().join("web")).unwrap()[..3], ["yarn", "install", "--prefer-offline"]);
    assert_eq!(offline_install(&r.path().join("api")).unwrap()[..2], ["npm", "ci"]);
    assert!(offline_install(r.path()).is_none());
    let n = NodeUnit { src: r.path().join("web/node_modules"), dst: r.path().join("x"), repo_dir: r.path().join("web"), wt_dir: r.path().join("web") };
    assert!(lock_same(&n));
    let other = repo_with(&[("web/yarn.lock", "# другой")]);
    assert!(!lock_same(&NodeUnit { wt_dir: other.path().join("web"), ..n }));
}

#[test]
fn pkg_cache_env_respects_owner() {
    let r = repo_with(&[("web/package.json", "{}"), ("web/yarn.lock", ""), ("pyproject.toml", ""), ("node_modules/x/package-lock.json", "")]);
    assert_eq!(package_managers(r.path()), vec!["yarn", "pip"]);
    let cache = tempfile::tempdir().unwrap();
    let cdir = |pm: &str| Some(cache.path().join(pm).to_string_lossy().into_owned());
    let (env, notes) = pkg_cache_env(r.path(), &|_| None, &cdir);
    assert_eq!(env, vec![("YARN_CACHE_FOLDER".to_string(), cdir("yarn").unwrap()), ("PIP_CACHE_DIR".to_string(), cdir("pip").unwrap())]);
    assert!(notes.is_empty() && cache.path().join("yarn").is_dir(), "папка кэша создана");
    // Владелец задал свою — не трогаем.
    let owner = |k: &str| (k == "YARN_CACHE_FOLDER").then(|| "/srv/yarn".to_string());
    let (env, notes) = pkg_cache_env(r.path(), &owner, &cdir);
    assert_eq!(env, vec![("PIP_CACHE_DIR".to_string(), cdir("pip").unwrap())]);
    assert!(notes[0].contains("задан владельцем"));
    // Менеджера нет — переменной нет.
    assert!(pkg_cache_env(r.path(), &|_| None, &|_| None).0.is_empty());
}

#[tokio::test]
async fn worktree_setup_brings_ignored_files_and_installs_on_lock_change() {
    let entry = json!({ "worktreeSetup": {
        "copy": ["never.yml"],
        "repos": { "server": {
            "copy": ["config/config.yml", "../x", "notes.txt"], "link": [".env"],
            "install": [{ "lock": "bun.lock", "run": "echo run >> installs.log" }]
        } }
    } });
    let s = WorktreeSetup::from_entry(&entry, "server");
    assert_eq!(s.link, vec![".env"]);
    assert_eq!(WorktreeSetup::from_entry(&entry, "client").copy, vec!["never.yml"], "у другого репозитория — общее");
    let r = repo_with(&[(".gitignore", "config/config.yml\n.env\ninstalls.log\nnode_modules\n"), ("tracked.txt", "t"), ("bun.lock", "v1")]);
    std::fs::create_dir_all(r.path().join("config")).unwrap();
    std::fs::write(r.path().join("config/config.yml"), "db: x").unwrap();
    std::fs::write(r.path().join(".env"), "A=1").unwrap();
    std::fs::write(r.path().join("notes.txt"), "n").unwrap();
    std::fs::create_dir_all(r.path().join("node_modules")).unwrap();
    let out = tempfile::tempdir().unwrap();
    let wt = out.path().join("wt");
    git(r.path(), &["worktree", "add", "-q", "-b", "task/1-a", &wt.to_string_lossy(), "main"]);
    std::fs::create_dir_all(wt.join("node_modules")).unwrap();
    let tc = out.path().join("cache");
    let ws = WarmSettings::default();
    let notes = setup::apply(&s, r.path(), &wt, &tc, &ws, &[]).await;
    assert_eq!(std::fs::read_to_string(wt.join("config/config.yml")).unwrap(), "db: x", "{notes:?}");
    assert!(std::fs::symlink_metadata(wt.join(".env")).unwrap().file_type().is_symlink());
    assert!(notes.iter().any(|n| n.contains("../x")) && notes.iter().any(|n| n.contains("git не игнорирует")), "{notes:?}");
    assert!(!wt.join("installs.log").exists(), "lock-файл как в основной копии, node_modules оттуда — без установки");
    std::fs::write(wt.join("bun.lock"), "v2").unwrap();
    setup::apply(&s, r.path(), &wt, &tc, &ws, &[]).await;
    setup::apply(&s, r.path(), &wt, &tc, &ws, &[]).await;
    assert_eq!(std::fs::read_to_string(wt.join("installs.log")).unwrap(), "run\n", "один раз на смену lock-файла");
    assert!(super::super::gitops::dirty(&wt).await.iter().all(|l| l.contains("bun.lock")));
}
