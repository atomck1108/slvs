use super::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use serde_json::json;
use std::collections::HashMap;

pub struct FakeEnv {
    pub vars: HashMap<String, String>,
    pub home: PathBuf,
}

impl Env for FakeEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }
    fn home(&self) -> PathBuf {
        self.home.clone()
    }
}

pub fn fake_env(home: &Path) -> FakeEnv {
    FakeEnv { vars: HashMap::new(), home: home.to_path_buf() }
}

/// `<appData>` подменного окружения на этой платформе.
fn app_data(home: &Path) -> PathBuf {
    app_data_dir(&fake_env(home))
}

#[test]
fn data_dir_created_on_first_use() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = data_dir(&fake_env(tmp.path()));
    assert_eq!(dir, app_data(tmp.path()).join("slvs"));
    assert!(dir.is_dir());
}

#[test]
fn desk_data_dir_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = fake_env(tmp.path());
    let own = tmp.path().join("own");
    env.vars.insert("DESK_DATA_DIR".into(), path_string(&own));
    assert_eq!(data_dir(&env), own);
    assert!(!app_data(tmp.path()).join("slvs").exists());
}

#[test]
fn layers_merge_shallow_and_nested() {
    let merged = merge_layers(&[
        json!({"port": 1, "claude": {"model": "a", "executable": null}, "vault": {"tasksDir": "T"}}),
        json!({"claude": {"model": "b"}, "projects": []}),
        json!({"port": 3, "vault": {"planFile": "P.md"}}),
    ]);
    assert_eq!(merged["port"], 3);
    assert_eq!(merged["claude"], json!({"model": "b", "executable": null}));
    assert_eq!(merged["vault"], json!({"tasksDir": "T", "planFile": "P.md"}));
    assert_eq!(merged["projectHints"], json!({}));
}

#[test]
fn build_expands_home_and_env_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(home.join("repos")).unwrap();
    std::fs::create_dir_all(home.join("vault/Bothub")).unwrap();
    let mut env = fake_env(&home);
    env.vars.insert("DESK_PORT".into(), "5000".into());
    let desk_root = tmp.path().join("harness/workspaCE");
    let merged = merge_layers(&[json!({
        "reposRoot": "~/repos",
        "vaultPath": "~/vault",
        "vault": {"tasksDir": "Bothub/задачи"},
        "redmineUrl": "https://r.example/",
        "remote": {"port": 9999},
        "projects": [{"id": "mega", "repos": ["~/repos/mega"], "agtx": true, "notesDir": "Mega/задачи"}],
    })]);
    let cfg = build_config(&merged, &env, &desk_root).unwrap();
    assert_eq!(cfg.port, 5000);
    assert_eq!(cfg.repos_root, path_string(&home.join("repos")));
    assert_eq!(cfg.redmine_url, "https://r.example");
    assert_eq!(cfg.remote.port, 9999);
    assert!(cfg.remote.enabled);
    assert_eq!(cfg.claude.cwd, cfg.repos_root);
    // reposRoot совпадает с cwd и отброшен; <волт>/Bothub существует.
    assert_eq!(cfg.claude.additional_directories, vec![path_string(&home.join("vault/Bothub"))]);
    assert_eq!(cfg.ignore_repos, vec!["workspaCE".to_string()]);
    assert_eq!(cfg.harness_path, None);
    assert_eq!(cfg.main_project.git, GitPolicy::Ask);
    let p = &cfg.projects[0];
    assert_eq!(p.name, "mega");
    assert_eq!(p.agtx.as_deref(), Some(path_string(&home.join("repos/mega")).as_str()));
    assert_eq!(p.git, GitPolicy::Merge);
    assert_eq!(p.claude.cwd, path_string(&home.join("repos/mega")));
}

#[test]
fn legacy_agtx_board_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_env(tmp.path());
    let projects = json!([
        {"id": "a", "repos": ["~/a"], "agtx": true},
        {"id": "b", "repos": ["~/b"], "agtx": {"autostart": false}},
        {"id": "c", "repos": ["~/c"], "agtx": {"path": "~/board"}},
    ]);
    let cfg = build_config(&merge_layers(&[json!({ "projects": projects })]), &env, tmp.path()).unwrap();
    assert_eq!(cfg.projects[0].agtx.as_deref(), Some(path_string(&tmp.path().join("a")).as_str()));
    assert_eq!(cfg.projects[1].agtx.as_deref(), Some(path_string(&tmp.path().join("b")).as_str()));
    assert_eq!(cfg.projects[2].agtx.as_deref(), Some(path_string(&tmp.path().join("board")).as_str()));
}

#[test]
fn models_and_project_model() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_env(tmp.path());
    let merged = merge_layers(&[json!({
        "claude": {"model": "sonnet", "models": ["gpt-5", {"id": "gemini-2.5-pro", "label": "Gemini Pro"}, {"id": " "}, "gpt-5", 3]},
        "projects": [{"id": "a", "claude": {"model": "gpt-5"}}, {"id": "b", "claude": {"model": ""}}],
    })]);
    let cfg = build_config(&merged, &env, tmp.path()).unwrap();
    assert_eq!(
        cfg.claude.models,
        vec![
            ModelOption { id: "gpt-5".into(), label: None },
            ModelOption { id: "gemini-2.5-pro".into(), label: Some("Gemini Pro".into()) },
        ]
    );
    assert_eq!(cfg.default_model("a").as_deref(), Some("gpt-5"));
    assert_eq!(cfg.default_model("b").as_deref(), Some("sonnet"));
    assert_eq!(cfg.default_model("main").as_deref(), Some("sonnet"));
}

#[test]
fn bad_project_id_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_env(tmp.path());
    let merged = merge_layers(&[json!({"projects": [{"id": "Bad Id"}]})]);
    assert!(build_config(&merged, &env, tmp.path()).is_err());
}

#[test]
fn main_project_from_top_level_keys_and_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_env(tmp.path());
    // Главный проект — ключи верхнего уровня, записи в `projects` нет.
    let old = build_config(&merge_layers(&[json!({"git": "ask", "autonomy": "project", "claude": {"model": "opus"}})]), &env, tmp.path()).unwrap();
    let m = &old.main_project;
    assert_eq!((m.id.as_str(), m.name.as_str()), (crate::projects::MAIN_PROJECT, crate::ext::MAIN_PROJECT_NAME));
    assert_eq!((m.git, m.autonomy, m.redmine, m.prod_mcp, m.auto_complete), (GitPolicy::Ask, true, true, true, Some(false)));
    assert!(!m.autonomy_all);
    assert_eq!(m.claude.model.as_deref(), Some("opus"));
    assert!(old.projects.is_empty());
    assert_eq!(old.project(crate::projects::MAIN_PROJECT), Some(m));
    assert_eq!(old.redmine_project().map(|p| p.id.as_str()), Some(crate::projects::MAIN_PROJECT));
    // Запись `projects` с id главного проекта перекрывает его настройки и не становится вторым проектом.
    let merged = merge_layers(&[json!({"git": "ask", "projects": [{"id": crate::projects::MAIN_PROJECT, "name": "BH", "git": "merge", "prodMcp": false, "redmine": false, "autoComplete": true}, {"id": "w", "redmine": true, "prodMcp": true, "autoComplete": false}]})]);
    let cfg = build_config(&merged, &env, tmp.path()).unwrap();
    let m = &cfg.main_project;
    assert_eq!((m.name.as_str(), m.git, m.redmine, m.prod_mcp, m.auto_complete), ("BH", GitPolicy::Merge, false, false, Some(true)));
    assert_eq!(cfg.project_ids(), [crate::projects::MAIN_PROJECT, "w"]);
    let w = cfg.project("w").unwrap();
    assert_eq!((w.redmine, w.prod_mcp, w.auto_complete), (true, true, Some(false)));
    assert_eq!(cfg.redmine_project().map(|p| p.id.as_str()), Some("w"));
}

#[test]
fn mr_links_off_per_project() {
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_env(tmp.path());
    let merged = merge_layers(&[json!({"projects": [{"id": "slvs", "mrLinks": false}, {"id": "w"}]})]);
    let cfg = build_config(&merged, &env, tmp.path()).unwrap();
    assert!(!cfg.project("slvs").unwrap().mr_links, "mrLinks: false читается из настроек проекта");
    assert!(cfg.project("w").unwrap().mr_links, "без ключа ссылка на MR остаётся");
    assert!(cfg.main_project.mr_links);
}

#[test]
fn remote_disabled_by_env_and_harness_found() {
    let tmp = tempfile::tempdir().unwrap();
    let harness = tmp.path().join("h");
    std::fs::create_dir_all(harness.join("workspaCE")).unwrap();
    std::fs::write(harness.join("harness.yaml"), "").unwrap();
    std::fs::write(harness.join("AGENTS.md"), "").unwrap();
    let mut env = fake_env(tmp.path());
    env.vars.insert("DESK_REMOTE".into(), "0".into());
    let cfg = build_config(&merge_layers(&[json!({})]), &env, &harness.join("workspaCE")).unwrap();
    assert!(!cfg.remote.enabled);
    assert_eq!(cfg.harness_path, Some(path_string(&harness)));
    let cfg = build_config(&merge_layers(&[json!({"harnessPath": null})]), &env, &harness.join("workspaCE")).unwrap();
    assert_eq!(cfg.harness_path, None);
}

#[test]
fn layered_files_from_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("ws");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(root.join("desk.config.json"), r#"{"port": 1, "redmineUrl": "https://a"}"#).unwrap();
    std::fs::write(root.join("desk.config.local.json"), r#"{"port": 2}"#).unwrap();
    std::fs::write(data.join("desk.config.json"), r#"{"redmineApiKey": " k "}"#).unwrap();
    let paths = Paths { desk_root: root.clone(), data_dir: data, web_dist: root.join("web/dist") };
    let cfg = load_config(&paths, &fake_env(tmp.path())).unwrap();
    assert_eq!(cfg.port, 2);
    assert_eq!(cfg.redmine_url, "https://a");
    assert_eq!(cfg.redmine_api_key.as_deref(), Some("k"));
}

#[test]
fn without_desk_root_embedded_config_stays_base() {
    // AppImage из меню: папки панели нет, desk_root == DATA_DIR, там лежит личный конфиг.
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = home.join(".config/slvs");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("desk.config.json"), r#"{"redmineApiKey": "k"}"#).unwrap();
    let paths = Paths { desk_root: data.clone(), data_dir: data.clone(), web_dist: data.join("web/dist") };
    let env = fake_env(&home);
    let cfg = load_config(&paths, &env).unwrap();
    let embedded: Value = serde_json::from_str(EMBEDDED_CONFIG).unwrap();
    let projects = embedded["projects"].as_array().map_or(0, Vec::len);
    if projects == 0 {
        return; // «голый» вариант: встроенный конфиг нейтральный, переносить нечего.
    }
    assert_eq!(cfg.projects.len(), projects, "проекты из встроенного конфига");
    // Пути (волт, репозитории) — из встроенного конфига, а не значения по умолчанию.
    let vault = embedded["vaultPath"].as_str().unwrap();
    assert_eq!(cfg.vault_path, path_string(&expand_home(vault, &home)));
    let repos = embedded["reposRoot"].as_str().unwrap();
    assert_eq!(cfg.repos_root, path_string(&expand_home(repos, &home)));
}

#[test]
fn embedded_config_parses() {
    let v: Value = serde_json::from_str(EMBEDDED_CONFIG).unwrap();
    assert_eq!(v["port"], 4317);
}

#[test]
fn scope_of_vault() {
    assert_eq!(vault_scope("/v", Some("Bothub/задачи")), "/v/Bothub");
    assert_eq!(vault_scope("/v", None), "/v");
}
