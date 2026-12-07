use super::*;

// ---------- общие настройки панели ----------

/// Общие ключи, которые меняет страница настроек (в личном слое `DATA_DIR/desk.config.json`).
const APP_KEYS: [(&str, &str); 6] = [
    ("claude.model", "string"),
    ("claude.executable", "string"),
    ("vaultPath", "string"),
    ("reposRoot", "string"),
    ("remote.enabled", "bool"),
    ("remote.port", "number"),
];

pub(super) fn app_view(desk: &crate::Desk) -> Value {
    let merged = config::load_merged(&desk.paths).unwrap_or_default();
    let mut m = Map::new();
    for (key, _) in APP_KEYS {
        let v = key.split('.').fold(&merged, |v, k| &v[k]);
        m.insert(key.into(), v.clone());
    }
    Value::Object(m)
}

/// Общие ключи, которые читаются только при запуске: волт и корень репозиториев — у служб, собранных
/// при старте (`Obsidian`, `GitService`), удалённый доступ — порт, который слушает сервер.
const RESTART_APP_KEYS: [&str; 4] = ["vaultPath", "reposRoot", "remote.enabled", "remote.port"];

/// `POST /api/settings/app` — `{ "claude.model": "…", "remote.enabled": false, … }`; `null` — убрать ключ
/// из личного слоя (останется значение из `desk.config.json`). Модель и путь к claude действуют сразу
/// (конфиг собирается заново), [`RESTART_APP_KEYS`] — после перезапуска.
pub(super) async fn route_app(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes)?;
    let _lock = store_lock();
    let before = app_view(&desk);
    let file = desk.paths.data_dir.join("desk.config.json");
    let mut layer = read_json(&file).filter(Value::is_object).unwrap_or_else(|| json!({}));
    for (key, kind) in APP_KEYS {
        let Some(v) = b.get(key) else { continue };
        let ok = match (kind, v) {
            (_, Value::Null) => true,
            ("string", Value::String(_)) | ("bool", Value::Bool(_)) => true,
            ("number", Value::Number(n)) => n.as_u64().is_some_and(|n| (1..=65535).contains(&n)),
            _ => false,
        };
        if !ok {
            return Err(err(400, format!("Некорректное значение {key}")));
        }
        let (path, last) = key.rsplit_once('.').unwrap_or(("", key));
        let mut node = &mut layer;
        for p in path.split('.').filter(|p| !p.is_empty()) {
            if !node[p].is_object() {
                node[p] = json!({});
            }
            node = &mut node[p];
        }
        let empty = v.as_str().is_some_and(|s| s.trim().is_empty());
        match node.as_object_mut() {
            Some(o) if v.is_null() || empty => {
                o.remove(last);
            }
            Some(o) => {
                o.insert(last.into(), v.clone());
            }
            None => {}
        }
    }
    write_atomic_private(&file, &serde_json::to_string_pretty(&layer).map_err(anyhow::Error::from)?).map_err(internal)?;
    let store = current_store(&desk)?;
    let after = app_view(&desk);
    if RESTART_APP_KEYS.iter().any(|k| before[*k] != after[*k]) {
        desk.settings.app_restart.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if desk.config().from_store {
        apply(&desk, validate(&desk, &store)?);
    }
    Ok(Json(view(&desk, &store)).into_response())
}
