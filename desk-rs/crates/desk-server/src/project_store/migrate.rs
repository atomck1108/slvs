use super::*;

fn git_str(g: GitPolicy) -> &'static str {
    match g {
        GitPolicy::Ask => "ask",
        GitPolicy::Merge => "merge",
    }
}

/// Перенос прежнего конфига в записи хранилища: (хранилище, секреты). Значения берутся такими, какими
/// панель их видела (политика git, автономия, папки Claude), чтобы поведение проектов не поменялось.
pub fn migrate(merged: &Value, env: &dyn Env, desk_root: &Path) -> anyhow::Result<(Value, Value)> {
    let old = config::build_config(merged, env, desk_root)?;
    let home = env.home();
    let main = &old.main_project;
    let overrides = merged["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(crate::projects::MAIN_PROJECT)))
        .cloned()
        .unwrap_or_else(|| json!({}));
    // Запись главного проекта: его запись `projects` (с неизвестными ключами, например `models`) плюс
    // ключи верхнего уровня, которыми его описывал старый конфиг.
    let mut e: Map<String, Value> = overrides.as_object().cloned().unwrap_or_default();
    e.insert("id".into(), json!(main.id));
    e.insert("name".into(), json!(main.name));
    e.insert("reposRoot".into(), json!(main.repos_root));
    e.insert("git".into(), json!(git_str(main.git)));
    e.insert("autonomy".into(), json!(crate::config::autonomy_str(main)));
    e.insert("autoComplete".into(), json!(main.auto_complete));
    let claude_v = &merged["claude"];
    let extra: Vec<String> = match claude_v.get("additionalDirectories").and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(Value::as_str).map(|d| config::resolve_path(d, &home)).collect(),
        None => vec![old.repos_root.clone(), config::vault_scope(&old.vault_path, Some(&old.vault.tasks_dir))],
    };
    e.insert("claude".into(), json!({ "cwd": main.claude.cwd, "additionalDirectories": extra }));
    let url = merged["redmineUrl"].as_str().map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
    e.insert(
        "redmine".into(),
        json!({ "enabled": main.redmine, "url": url, "envFallback": true }),
    );
    e.insert("prodMcp".into(), json!(main.prod_mcp));
    e.insert("vault".into(), merged["vault"].clone());
    e.insert("hints".into(), merged["projectHints"].clone());
    e.insert("redmineBoard".into(), json!({ "agtx": merged[crate::ext::BOARD_KEY]["agtx"].clone() }));
    // У главного проекта GitHub не подтягивался (задачи — из Redmine).
    e.insert("taskSources".into(), json!({ "github": false }));
    // Репозитории главного проекта — в его запись (раньше брались на лету из доски agtx).
    if no_repos(e.get("repos")) && !main.repo_list.is_empty() {
        e.insert("repos".into(), Value::Array(main.repo_list.iter().map(repo_value).collect()));
    }
    let mut projects = vec![Value::Object(e)];
    for raw in merged["projects"].as_array().into_iter().flatten() {
        let Some(id) = raw["id"].as_str() else { continue };
        if id == crate::projects::MAIN_PROJECT {
            continue;
        }
        let Some(p) = old.project(id) else { continue };
        let mut entry = raw.as_object().cloned().unwrap_or_default();
        entry.insert("git".into(), json!(git_str(p.git)));
        entry.insert("autonomy".into(), json!(crate::config::autonomy_str(p)));
        projects.push(Value::Object(entry));
    }
    upgrade(&mut projects, merged, env, desk_root);
    let mut secrets = Map::new();
    if let Some(key) = &old.redmine_api_key {
        let owner = old.redmine_project().map_or(main.id.clone(), |p| p.id.clone());
        secrets.insert(owner, json!({ "redmineApiKey": key }));
    }
    let store = json!({
        "version": 1,
        "migratedAt": crate::util::iso_now(),
        "migratedFrom": ["desk.config.json", "desk.config.local.json", "DATA_DIR/desk.config.json"],
        "projects": projects,
    });
    Ok((store, Value::Object(secrets)))
}

/// Ключ записи проекта с прежними настройками доски agtx (`redmineBoard`, `agtx`): доски agtx больше
/// нет, но по ним один раз импортируются её задачи (`board/migrate.rs`), поэтому данные не выбрасываются.
pub const LEGACY_AGTX: &str = "legacyAgtx";

fn repo_value(r: &config::ProjectRepo) -> Value {
    let mut v = json!({ "name": r.name, "path": r.path });
    if let Some(remote) = &r.remote {
        v["host"] = json!(remote.kind.as_str());
        v["url"] = json!(remote.web_url());
    }
    v
}

fn no_repos(repos: Option<&Value>) -> bool {
    repos.and_then(Value::as_array).is_none_or(|a| a.is_empty())
}

pub(super) fn empty_repos(entry: &Value) -> bool {
    no_repos(entry.get("repos"))
}

/// Записи проектов к нынешнему виду (при переносе и при каждом старте):
/// - у проекта с Redmine без своих `repos` — репозитории прежней доски agtx (`redmineBoard.agtx.repos`,
///   подсказки `hints`) или, если их нет, главного проекта старого конфига (`redmineBoard.agtx`, `projectHints`).
///   Раньше они не записывались и брались на лету из доски agtx: выключил её на странице настроек —
///   у проекта не осталось репозиториев, своей доски и заведения задач. Заданные владельцем `repos` не трогаются;
/// - ключи доски agtx (`redmineBoard`, `agtx`) уходят в `legacyAgtx`.
///
/// Что поменялось — строками для журнала; пусто — запись не менялась.
pub fn upgrade(projects: &mut [Value], merged: &Value, env: &dyn Env, desk_root: &Path) -> Vec<String> {
    let mut log = Vec::new();
    let home = env.home();
    let old = config::build_config(merged, env, desk_root).ok();
    let repos_root = old.as_ref().map_or_else(|| config::path_string(&home), |o| o.repos_root.clone());
    let ignore = old.as_ref().map(|o| o.ignore_repos.clone()).unwrap_or_default();
    let hints_top = old.as_ref().map(|o| o.project_hints.clone()).unwrap_or_default();
    for entry in projects.iter_mut() {
        let Some(id) = entry["id"].as_str().map(String::from) else { continue };
        let (redmine, _, _) = config::redmine_of(entry);
        if redmine && empty_repos(entry) {
            let root = entry["reposRoot"].as_str().filter(|s| !s.trim().is_empty()).map_or_else(|| repos_root.clone(), |r| config::resolve_path(r, &home));
            let hints = entry.get("hints").filter(|v| v.is_object()).map(config::project_hints_of).unwrap_or_else(|| hints_top.clone());
            let from_board: Vec<config::ProjectRepo> = config::legacy_board(entry)
                .map(|b| crate::redmine_board::from_config(&b["agtx"], &root, &hints, &ignore, &home).repos)
                .unwrap_or_default()
                .into_iter()
                .map(|r| config::ProjectRepo { name: r.name, path: r.path, remote: None })
                .collect();
            let found = if from_board.is_empty() {
                old.as_ref().filter(|o| o.main_project.id == id).map(|o| o.main_project.repo_list.clone()).unwrap_or_default()
            } else {
                from_board
            };
            if !found.is_empty() {
                let names: Vec<&str> = found.iter().map(|r| r.name.as_str()).collect();
                log.push(format!("проект {id}: репозитории из прежней доски agtx и старого конфига — {}", names.join(", ")));
                entry["repos"] = Value::Array(found.iter().map(repo_value).collect());
            }
        }
        let Some(obj) = entry.as_object_mut() else { continue };
        for key in ["redmineBoard", "agtx"] {
            let Some(v) = obj.remove(key) else { continue };
            if v.is_null() || v == Value::Bool(false) {
                continue;
            }
            let legacy = obj.entry(LEGACY_AGTX).or_insert_with(|| json!({}));
            if let Some(l) = legacy.as_object_mut() {
                l.entry(key).or_insert(v);
            }
            log.push(format!("проект {id}: настройка доски agtx `{key}` убрана (сохранена в {LEGACY_AGTX})"));
        }
    }
    log
}
