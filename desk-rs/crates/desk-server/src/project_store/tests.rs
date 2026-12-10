use super::*;
use crate::config::tests::fake_env;
use crate::config::{build_config, build_config_with, load_config, load_merged, merge_layers};

/// Папки, которые видит конфиг: репозитории главного проекта (git), Gearsmiths, KIOSK, волт.
fn tree(home: &Path) {
    for r in ["CodeProjects/client", "CodeProjects/server", "CodeProjects/admin", "mega"] {
        std::fs::create_dir_all(home.join(r).join(".git")).unwrap();
    }
    for d in ["KIOSK", "vault/Acme/задачи", "vault/Gearsmiths/задачи", "vault/KIOSK/задачи", "extra"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
}

/// Конфиг из файла: главный проект — ключами верхнего уровня и записью-перекрытием в `projects`.
fn old_config() -> Value {
    json!({
        "port": 4317,
        "redmineUrl": "https://red.example.org/",
        "redmineApiKey": "secret-key",
        "reposRoot": "~/CodeProjects",
        "vaultPath": "~/vault",
        "vault": { "tasksDir": "Acme/задачи", "projectsDir": "Acme/Проекты", "planFile": "Acme/План работ.md" },
        "git": "ask",
        "claude": { "model": "opus", "additionalDirectories": ["~/CodeProjects", "~/vault/Acme", "~/extra"] },
        (crate::ext::BOARD_KEY): { "agtx": { "repos": ["client", "server"], "tui": "all", "redmineComments": true } },
        "projectHints": { "vectors": { "Front": ["client"], "API": ["server"] }, "keywords": { "админк": ["admin"] } },
        "projects": [
            {
                "id": "gearsmiths", "name": "Gearsmiths", "repos": ["~/mega"], "github": "owner/Gearsmiths",
                "agtx": true, "notesDir": "Gearsmiths/задачи", "git": "merge", "autonomy": "project",
                "claude": { "model": "gpt-5" }
            },
            {
                "id": "kiosk", "name": "KIOSK", "reposRoot": "~/KIOSK", "bugsFile": "~/KIOSK/BUGS.md",
                "notesDir": "KIOSK/задачи", "claude": { "cwd": "~/KIOSK" }, "autonomy": "project",
                "models": { "fallback": ["sonnet", "gpt-5"] }
            },
            {
                "id": crate::projects::MAIN_PROJECT, "name": "Acme", "autonomy": "project",
                "repos": [
                    { "name": "client", "path": "~/CodeProjects/client", "host": "gitlab", "url": "https://gitlab.example.org/bh/client" },
                    { "name": "server", "path": "~/CodeProjects/server", "url": "https://github.com/bh/server" }
                ],
                "defaultRepo": "server",
                "models": { "fallback": ["opus", "sonnet"] }
            }
        ]
    })
}

fn assert_same(old: &DeskConfig, new: &DeskConfig) {
    assert_eq!(old.project_ids(), new.project_ids());
    for (a, b) in old.all_projects().zip(new.all_projects()) {
        let (mut a, b) = (a.clone(), b.clone());
        // У главного модель — общая `claude.model`; в хранилище её у проекта нет, и она тоже общая.
        assert_eq!(old.default_model(&a.id), new.default_model(&b.id), "модель {}", a.id);
        if a.id == old.main_project.id {
            a.claude.model = b.claude.model.clone();
        }
        assert_eq!(a, b, "проект {}", a.id);
    }
    assert_eq!(old.redmine_url, new.redmine_url);
    assert_eq!(old.redmine_api_key, new.redmine_api_key);
    assert_eq!(old.vault, new.vault);
    assert_eq!(old.project_hints, new.project_hints);
    assert_eq!(old.redmine_board, new.redmine_board);
    assert_eq!(old.board_project, new.board_project);
    assert_eq!(old.claude, new.claude);
    assert_eq!(old.repos_root, new.repos_root);
    assert_eq!(format!("{:?}", old.failover), format!("{:?}", new.failover));
    assert_eq!(old.redmine_project().map(|p| &p.id), new.redmine_project().map(|p| &p.id));
}

#[test]
fn migration_keeps_effective_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    tree(home);
    let env = fake_env(home);
    let merged = merge_layers(&[old_config()]);
    let root = home.join("harness/workspaCE");
    let old = build_config(&merged, &env, &root).unwrap();
    // Проверка самой выборки: главный проект — ask, Redmine, MCP прода, доска по client и server.
    assert_eq!(old.main_project.git, GitPolicy::Ask);
    assert!(old.main_project.redmine && old.main_project.prod_mcp && old.main_project.autonomy);
    assert_eq!(old.redmine_board.repos.len(), 2);
    assert_eq!(old.main_project.repo_list[0].name, "server", "defaultRepo — первым");

    let (store, secrets) = migrate(&merged, &env, &root).unwrap();
    assert!(!store.to_string().contains("secret-key"), "ключ — не в записях проектов");
    assert_eq!(secrets[crate::projects::MAIN_PROJECT]["redmineApiKey"], "secret-key");
    let input = StoreInput { projects: store["projects"].as_array().unwrap().clone(), secrets };
    let new = build_config_with(&merged, Some(&input), &env, &root).unwrap();
    assert!(new.from_store && !old.from_store);
    assert_same(&old, &new);
}

#[test]
fn migration_without_main_override_and_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    tree(home);
    let env = fake_env(home);
    let mut cfg = old_config();
    cfg["projects"].as_array_mut().unwrap().retain(|p| p["id"] != crate::projects::MAIN_PROJECT);
    cfg.as_object_mut().unwrap().remove("claude");
    cfg.as_object_mut().unwrap().remove("redmineApiKey");
    cfg.as_object_mut().unwrap().remove(crate::ext::BOARD_KEY);
    let merged = merge_layers(&[cfg]);
    let root = home.join("harness/workspaCE");
    let old = build_config(&merged, &env, &root).unwrap();
    let (store, secrets) = migrate(&merged, &env, &root).unwrap();
    let input = StoreInput { projects: store["projects"].as_array().unwrap().clone(), secrets };
    let new = build_config_with(&merged, Some(&input), &env, &root).unwrap();
    assert_same(&old, &new);
}

#[test]
fn load_config_migrates_once_and_keeps_old_files() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    tree(home);
    let root = home.join("harness/workspaCE");
    let data = home.join(".config/slvs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let mut base = old_config();
    let key = base.as_object_mut().unwrap().remove("redmineApiKey").unwrap();
    std::fs::write(root.join("desk.config.json"), base.to_string()).unwrap();
    let personal = json!({ "redmineApiKey": key }).to_string();
    std::fs::write(data.join("desk.config.json"), &personal).unwrap();
    let paths = Paths { desk_root: root.clone(), data_dir: data.clone(), web_dist: root.join("web/dist") };
    let env = fake_env(home);
    let old = build_config(&load_merged(&paths).unwrap(), &env, &root).unwrap();

    let first = load_config(&paths, &env).unwrap();
    assert!(first.from_store);
    assert!(store_file(&data).is_file() && secrets_file(&data).is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for f in [store_file(&data), secrets_file(&data)] {
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600, "{}", f.display());
        }
    }
    assert_same(&old, &first);
    // Старые файлы не тронуты.
    assert_eq!(std::fs::read_to_string(data.join("desk.config.json")).unwrap(), personal);
    assert_eq!(std::fs::read_to_string(root.join("desk.config.json")).unwrap(), base.to_string());

    // Второй старт читает хранилище; правка хранилища действует, правка старого конфига — нет.
    let mut store = read_store(&data).unwrap();
    let mega = store["projects"].as_array_mut().unwrap().iter_mut().find(|p| p["id"] == "gearsmiths").unwrap();
    mega["name"] = json!("Мегаструктура");
    save_store(&data, &store).unwrap();
    let mut changed = base.clone();
    changed["git"] = json!("merge");
    std::fs::write(root.join("desk.config.json"), changed.to_string()).unwrap();
    let second = load_config(&paths, &env).unwrap();
    assert_eq!(second.project("gearsmiths").unwrap().name, "Мегаструктура");
    assert_eq!(second.main_project.git, GitPolicy::Ask, "главный проект по-прежнему ask");
}

#[test]
fn redmine_and_board_are_per_project() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    tree(home);
    let env = fake_env(home);
    let merged = merge_layers(&[old_config()]);
    let root = home.join("harness/workspaCE");
    let (mut store, secrets) = migrate(&merged, &env, &root).unwrap();
    let projects = store["projects"].as_array_mut().unwrap();
    // Главный проект без Redmine; у Gearsmiths — свой Redmine.
    projects[0]["redmine"]["enabled"] = json!(false);
    let mega = projects.iter_mut().find(|p| p["id"] == "gearsmiths").unwrap();
    mega["redmine"] = json!({ "enabled": true, "url": "https://tracker.example.com/" });
    let mut secrets = secrets;
    secrets["gearsmiths"] = json!({ "redmineApiKey": "mega-key" });
    let input = StoreInput { projects: store["projects"].as_array().unwrap().clone(), secrets };
    let cfg = build_config_with(&merged, Some(&input), &env, &root).unwrap();
    let r = cfg.redmine_project().unwrap();
    assert_eq!(r.id, "gearsmiths");
    assert_eq!(r.redmine_url.as_deref(), Some("https://tracker.example.com"));
    assert!(!r.redmine_env_fallback, "у нового Redmine ключ не ищется в REDMINE_API_KEY");
    assert_eq!(cfg.redmine_url, "https://tracker.example.com");
    assert_eq!(cfg.redmine_api_key.as_deref(), Some("mega-key"));
    // Доска задач Redmine — у проекта с Redmine (своя доска Gearsmiths).
    assert_eq!(cfg.board_project.as_deref(), Some("gearsmiths"));
    assert!(!cfg.main_project.redmine);
    assert!(format!("{:?}", r.redmine_api_key) == "Some(***)", "ключ не печатается");
}

#[test]
fn task_sources_and_new_project() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    tree(home);
    let env = fake_env(home);
    let merged = merge_layers(&[old_config()]);
    let root = home.join("harness/workspaCE");
    let (mut store, secrets) = migrate(&merged, &env, &root).unwrap();
    let projects = store["projects"].as_array_mut().unwrap();
    projects.iter_mut().find(|p| p["id"] == "gearsmiths").unwrap()["taskSources"] = json!({ "github": false });
    projects.push(json!({ "id": "new-one", "name": "Новый", "repos": [], "git": "ask", "autonomy": "ask", "claude": { "cwd": "~/extra" } }));
    let input = StoreInput { projects: store["projects"].as_array().unwrap().clone(), secrets };
    let cfg = build_config_with(&merged, Some(&input), &env, &root).unwrap();
    assert_eq!(cfg.project("gearsmiths").unwrap().github, None);
    let n = cfg.project("new-one").unwrap();
    assert_eq!((n.git, n.autonomy, n.redmine, n.prod_mcp), (GitPolicy::Ask, false, false, false));
    assert_eq!(n.claude.cwd, crate::config::path_string(&home.join("extra")));
    // Повтор id — ошибка, а не тихая подмена.
    let mut dup = input.clone();
    dup.projects.push(json!({ "id": "kiosk", "name": "x" }));
    assert!(build_config_with(&merged, Some(&dup), &env, &root).is_err());
}

#[test]
fn prod_mcp_files_per_project() {
    assert_eq!(crate::prod_mcp::prefix_of("acme"), "acme-prod");
    assert_eq!(crate::prod_mcp::prefix_of("gearsmiths"), "gearsmiths-prod");
    let tmp = tempfile::tempdir().unwrap();
    tree(tmp.path());
    let env: std::sync::Arc<dyn Env + Send + Sync> = std::sync::Arc::new(fake_env(tmp.path()));
    let merged = merge_layers(&[old_config()]);
    let cfg = build_config(&merged, &*env, &tmp.path().join("w")).unwrap();
    let data = tmp.path().join("data");
    let main = crate::prod_mcp::McpPaths::for_project(&cfg.main_project, env.clone(), &data);
    assert_eq!(main.config_file(), data.join(format!("mcp/{}.json", crate::prod_mcp::prefix_of(crate::projects::MAIN_PROJECT))), "у главного проекта — те же правила имён");
    assert_eq!(main.env_file(), data.join(format!("{}-mcp.env", crate::prod_mcp::prefix_of(crate::projects::MAIN_PROJECT))));
    let mega = crate::prod_mcp::McpPaths::for_project(cfg.project("gearsmiths").unwrap(), env, &data);
    assert_eq!(mega.config_file(), data.join("mcp/gearsmiths-prod.json"));
}

#[test]
fn store_cache_follows_saves_and_outside_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let age = || std::fs::File::options().write(true).open(store_file(data)).unwrap().set_modified(old).unwrap();
    assert!(store_shared(data).is_none());
    save_store(data, &json!({ "projects": [{ "id": "a", "name": "A" }] })).unwrap();
    age();
    let first = store_shared(data).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &store_shared(data).unwrap()), "неизменный файл не перечитывается");
    assert_eq!(stored_project(data, "a").unwrap()["name"], "A");
    save_store(data, &json!({ "projects": [{ "id": "a", "name": "B" }] })).unwrap();
    age();
    assert_eq!(stored_project(data, "a").unwrap()["name"], "B", "своё сохранение видно сразу");
    std::fs::write(store_file(data), json!({ "projects": [{ "id": "a", "name": "C" }] }).to_string()).unwrap();
    assert_eq!(read_store(data).unwrap()["projects"][0]["name"], "C", "правка снаружи подхвачена");
    std::fs::remove_file(store_file(data)).unwrap();
    assert!(read_store(data).is_none());
}

#[test]
fn atomic_write_is_private() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("a/b.json");
    write_atomic_private(&f, "{}").unwrap();
    write_atomic_private(&f, "[]").unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "[]");
    assert_eq!(std::fs::read_dir(tmp.path().join("a")).unwrap().count(), 1, "временных файлов не осталось");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn communication_style_is_live() {
    // Стиль общения читается при запуске сессии: его правка не требует перезапуска панели.
    let before = json!({ "version": 1, "projects": [{ "id": "mega", "name": "Mega" }] });
    let mut after = before.clone();
    after["communicationStyle"] = json!({ "curator": "на ты" });
    after["projects"][0]["communicationStyle"] = json!({ "curator": "кратко", "agents": "подробно" });
    assert_eq!(without_live(Some(&before.to_string())), without_live(Some(&after.to_string())));
    after["projects"][0]["name"] = json!("Другое");
    assert_ne!(without_live(Some(&before.to_string())), without_live(Some(&after.to_string())));
}

// ---------- чистый старт ----------

/// Упакованное приложение: папка панели совпадает с DATA_DIR, основной конфиг — встроенный.
fn packaged(home: &Path) -> Paths {
    let data = home.join("data");
    std::fs::create_dir_all(&data).unwrap();
    Paths { desk_root: data.clone(), data_dir: data.clone(), web_dist: data.join("web/dist") }
}

fn install_clone(home: &Path, data: &Path) {
    let clone = home.join("slvs-src");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    let info = json!({ "repo": clone, "branch": "main", "commit": "abc" });
    std::fs::write(data.join("install.json"), info.to_string()).unwrap();
}

#[test]
fn clean_start_has_only_slvs() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    install_clone(tmp.path(), &paths.data_dir);
    let cfg = load_config(&paths, &fake_env(tmp.path())).unwrap();
    assert_eq!(cfg.project_ids(), ["slvs"]);
    assert!(cfg.from_store);
    let store = read_store(&paths.data_dir).unwrap();
    assert_eq!(store["projects"].as_array().unwrap().len(), 1);
    assert!(!store.to_string().contains("gearsmiths") && !store.to_string().contains("kiosk"));
    // Второй старт — то же самое, S.L.V.S. не дублируется.
    assert_eq!(load_config(&paths, &fake_env(tmp.path())).unwrap().project_ids(), ["slvs"]);
}

#[test]
fn clean_start_without_install_is_empty_project() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    let cfg = load_config(&paths, &fake_env(tmp.path())).unwrap();
    assert_eq!(cfg.project_ids(), [EMPTY_PROJECT_ID]);
    let p = cfg.project(EMPTY_PROJECT_ID).unwrap();
    assert_eq!(p.name, "Мой проект");
    assert_eq!(p.git, GitPolicy::Ask);
    assert!(!p.autonomy);
    assert_eq!(p.claude.cwd, config::path_string(tmp.path()));
}

#[test]
fn old_install_still_migrates_embedded_config() {
    let Some((want, _)) = embedded_projects() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    // История чатов — признак старой установки.
    std::fs::write(paths.data_dir.join("sessions.json"), "{}").unwrap();
    let ids = load_config(&paths, &fake_env(tmp.path())).unwrap().project_ids();
    assert!(want.iter().all(|w| ids.contains(w)), "{ids:?}");
    // Личный конфиг в DATA_DIR — тоже.
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    std::fs::write(paths.data_dir.join("desk.config.json"), "{}").unwrap();
    assert!(load_config(&paths, &fake_env(tmp.path())).unwrap().project_ids().len() > 1);
}

#[test]
fn existing_store_is_not_touched_by_clean_start() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    let store = json!({ "version": 1, "selfProjectAdded": true, "projects": [{ "id": "mine", "name": "Моё" }] });
    save_store(&paths.data_dir, &store).unwrap();
    assert_eq!(load_config(&paths, &fake_env(tmp.path())).unwrap().project_ids(), ["mine"]);
}

#[test]
fn clean_install_uses_neutral_base_config_but_old_one_keeps_embedded() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    let env = fake_env(tmp.path());
    for _ in 0..2 {
        // До и после первого старта (когда хранилище уже есть) основной слой нейтральный.
        let text = load_merged(&paths).unwrap().to_string().to_lowercase();
        let mut words = vec!["obsidian".to_string(), "webstorm".to_string()];
        words.extend(embedded_projects().map(|(ids, _)| ids).unwrap_or_default());
        for word in &words {
            assert!(!text.contains(word), "{word} в конфиге чистой установки: {text}");
        }
        load_config(&paths, &env).unwrap();
    }
    let Some((_, name)) = embedded_projects() else { return };
    // Старая установка по-прежнему на встроенном конфиге.
    let tmp = tempfile::tempdir().unwrap();
    let paths = packaged(tmp.path());
    std::fs::write(paths.data_dir.join("sessions.json"), "{}").unwrap();
    assert!(load_merged(&paths).unwrap().to_string().contains(&name));
    load_config(&paths, &fake_env(tmp.path())).unwrap();
    assert!(load_merged(&paths).unwrap().to_string().contains(&name), "после переноса — тоже");
}

/// Проекты встроенного конфига (id в нижнем регистре и имя первого). В сборке для передачи
/// конфиг нейтральный, без проектов, — переносить нечего, такие проверки пропускаются.
fn embedded_projects() -> Option<(Vec<String>, String)> {
    let embedded: Value = serde_json::from_str(config::EMBEDDED_CONFIG).unwrap();
    let list = embedded["projects"].as_array().filter(|a| !a.is_empty())?;
    let ids = list.iter().filter_map(|p| p["id"].as_str()).map(str::to_lowercase).collect();
    Some((ids, list[0]["name"].as_str().unwrap_or_default().to_string()))
}

#[test]
fn migration_without_redmine_url_has_no_default_address() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    tree(home);
    let env = fake_env(home);
    let mut cfg = old_config();
    cfg.as_object_mut().unwrap().remove("redmineUrl");
    let merged = merge_layers(&[cfg]);
    let root = home.join("harness/workspaCE");
    let (store, _) = migrate(&merged, &env, &root).unwrap();
    let main = store["projects"].as_array().unwrap().iter().find(|p| p["id"] == crate::projects::MAIN_PROJECT).unwrap();
    assert!(main["redmine"]["url"].is_null(), "{}", main["redmine"]);
    assert_eq!(build_config(&merged, &env, &root).unwrap().redmine_url, "");
}

#[test]
fn merge_new_secrets_keeps_existing() {
    let mut all = json!({ "a": { "redmineApiKey": "old" } });
    merge_new_secrets(&mut all, &json!({ "a": { "redmineApiKey": "new" }, "b": { "gitlabToken": "t" } }));
    assert_eq!(all, json!({ "a": { "redmineApiKey": "old" }, "b": { "gitlabToken": "t" } }));
}

/// Мастер первого запуска: заглушка главного проекта чистого профиля — не проект пользователя;
/// с Redmine, переименованная или рядом с другим проектом — уже его.
#[test]
fn onboarding_skips_placeholder_main() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let env = fake_env(home);
    let clean: Value = serde_json::from_str(include_str!("../../clean.config.json")).unwrap();
    let merged = merge_layers(&[clean]);
    let (store, secrets) = migrate(&merged, &env, &home.join("root")).unwrap();
    let user = |store: &Value, secrets: &Value, env_redmine: bool| project_entries(store).filter(|p| !placeholder_main(p, secrets, env_redmine)).count();
    assert_eq!(user(&store, &secrets, false), 0);
    assert_eq!(user(&store, &secrets, true), 1, "REDMINE_URL в окружении — главный проект настроен");
    let mut renamed = store.clone();
    renamed["projects"][0]["name"] = json!("Мой проект");
    assert_eq!(user(&renamed, &secrets, false), 1);
    let mut redmine = store.clone();
    redmine["projects"][0]["redmine"]["url"] = json!("https://redmine.example");
    assert_eq!(user(&redmine, &secrets, false), 1);
    assert_eq!(user(&store, &json!({ (crate::projects::MAIN_PROJECT): { "redmineApiKey": "k" } }), false), 1);
    let mut more = store.clone();
    more["projects"].as_array_mut().unwrap().push(json!({ "id": "app", "name": "App" }));
    assert_eq!(user(&more, &secrets, false), 1);
    // Список проектов: заглушка видна, пока она одна, и уходит, когда у пользователя есть свой проект.
    assert_eq!(hidden_placeholder_in(&store, &secrets, false), None);
    assert_eq!(hidden_placeholder_in(&more, &secrets, false).as_deref(), Some(crate::projects::MAIN_PROJECT));
    assert_eq!(hidden_placeholder_in(&renamed, &secrets, false), None);
}
