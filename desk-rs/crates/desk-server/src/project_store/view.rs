use super::*;

pub(super) fn err(status: u16, msg: impl Into<String>) -> ApiError {
    ApiError::new(status, msg)
}

/// Внутренняя ошибка (500) с цепочкой причин.
pub(super) fn internal(e: impl std::fmt::Display) -> ApiError {
    err(500, format!("{e:#}"))
}

/// Записи проектов хранилища (не массив — пусто).
pub(super) fn project_entries(store: &Value) -> impl Iterator<Item = &Value> {
    store["projects"].as_array().into_iter().flatten()
}

/// Записи проектов, перенесённые из хранилища (в нём остаётся `null`).
pub(super) fn take_projects(store: &mut Value) -> Vec<Value> {
    match store["projects"].take() {
        Value::Array(list) => list,
        _ => Vec::new(),
    }
}

pub(super) fn projects_mut(store: &mut Value, lang: Lang) -> Result<&mut Vec<Value>, ApiError> {
    store["projects"].as_array_mut().ok_or_else(|| err(500, store_damaged(lang)))
}

pub(super) fn store_damaged(lang: Lang) -> &'static str {
    lang.tr("Хранилище повреждено", "The settings store is damaged")
}

pub(super) fn has_project(store: &Value, id: &str) -> bool {
    project_entries(store).any(|p| p["id"].as_str() == Some(id))
}

pub(super) fn secret_flags(secrets: &Value, pid: &str) -> Value {
    let mut m = Map::new();
    for k in SECRET_KEYS {
        let set = secrets[pid][k].as_str().is_some_and(|s| !s.trim().is_empty());
        m.insert(k.into(), json!(set));
    }
    Value::Object(m)
}

/// Секреты не хранятся в записях проекта: если такой ключ туда попал — вырезать.
pub(super) fn strip_secret_fields(entry: &mut Map<String, Value>) {
    for k in SECRET_KEYS {
        entry.remove(k);
    }
    if let Some(r) = entry.get_mut("redmine").and_then(Value::as_object_mut) {
        r.remove("apiKey");
        r.remove("key");
    }
}

/// Хранилище из файла или (до первого сохранения, например без папки данных) — из текущего конфига.
pub(crate) fn current_store(desk: &crate::Desk) -> Result<Value, ApiError> {
    if let Some(s) = read_store(&desk.paths.data_dir) {
        return Ok(s);
    }
    let merged = config::load_merged(&desk.paths).map_err(internal)?;
    let (store, secrets) = migrate(&merged, &*desk.env, &desk.paths.desk_root).map_err(internal)?;
    let mut all = read_secrets(&desk.paths.data_dir);
    merge_new_secrets(&mut all, &secrets);
    save_secrets(&desk.paths.data_dir, &all).map_err(internal)?;
    Ok(store)
}

/// Проверка: из такого хранилища собирается конфиг (иначе сохранять нельзя).
pub(crate) fn validate(desk: &crate::Desk, store: &Value) -> Result<DeskConfig, ApiError> {
    let merged = config::load_merged(&desk.paths).map_err(internal)?;
    let input = StoreInput { projects: project_entries(store).cloned().collect(), secrets: read_secrets(&desk.paths.data_dir) };
    config::build_config_with(&merged, Some(&input), &*desk.env, &desk.paths.desk_root).map_err(|e| err(400, format!("{e:#}")))
}

/// Без своих `repos` — git-репозитории из папки `reposRoot` (как их берёт конфиг), для показа в настройках.
fn found_repos(entry: &Value, ignore: &[String], home: &Path) -> Option<Vec<Value>> {
    if !empty_repos(entry) {
        return None;
    }
    let root = entry["reposRoot"].as_str().map(str::trim).filter(|s| !s.is_empty())?;
    let found = config::root_repos(&config::resolve_path(root, home), ignore);
    Some(found.into_iter().map(|r| json!({ "name": r.name, "path": r.path })).collect())
}

pub(crate) fn view(desk: &crate::Desk, store: &Value) -> Value {
    let secrets = read_secrets(&desk.paths.data_dir);
    let cfg = desk.config();
    let home = desk.env.home();
    let running: Vec<String> = cfg.project_ids();
    let projects: Vec<Value> = project_entries(store)
        .map(|p| {
            let id = p["id"].as_str().unwrap_or("");
            let mut v = p.clone();
            if let Some(o) = v.as_object_mut() {
                strip_secret_fields(o);
                o.insert("secrets".into(), secret_flags(&secrets, id));
                o.insert("running".into(), json!(running.iter().any(|r| r == id)));
                if let Some(found) = found_repos(p, &cfg.ignore_repos, &home) {
                    o.insert("foundRepos".into(), json!(found));
                }
            }
            v
        })
        .collect();
    json!({
        "projects": projects,
        "restartNeeded": desk.settings.restart_needed(&desk.paths.data_dir) || !cfg.from_store,
        "storeFile": crate::env_resolve::tilde(&store_file(&desk.paths.data_dir), &desk.env.home()),
        "migratedAt": store["migratedAt"],
        "redmineProject": cfg.redmine_project().map(|p| p.id.clone()),
        "boardProject": cfg.board_project,
        "app": app_view(desk),
        "selfProject": crate::board::selfproj::view(desk, store),
        "communicationStyle": store[crate::board::style::LIVE_KEY],
    })
}
