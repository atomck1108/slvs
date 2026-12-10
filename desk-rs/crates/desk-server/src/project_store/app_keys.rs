use super::*;

// ---------- общие настройки панели ----------

/// Общие ключи, которые меняет страница настроек (в личном слое `DATA_DIR/desk.config.json`).
const APP_KEYS: [(&str, &str); 8] = [
    ("claude.model", "string"),
    ("claude.executable", "string"),
    ("vaultPath", "string"),
    ("reposRoot", "string"),
    ("remote.enabled", "bool"),
    ("remote.port", "number"),
    // Мастер первого запуска пройден или пропущен (`GET /api/onboarding`): сам больше не показывается.
    ("onboarding.done", "bool"),
    // Язык интерфейса: `ru`, `en`; нет ключа — по локали системы (`i18n.rs`).
    ("ui.lang", "string"),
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

/// Заглушка главного проекта, которую хранилище заводит само на чистом профиле (без неё конфиг не
/// собирается): имя по умолчанию, ни адреса, ни ключа Redmine (репозитории она находит сама в
/// `reposRoot`, это не выбор пользователя). Не проект пользователя — мастер первого запуска её не считает.
pub(super) fn placeholder_main(entry: &Value, secrets: &Value, env_redmine: bool) -> bool {
    let blank = |v: &Value| v.as_str().is_none_or(|s| s.trim().is_empty());
    entry["id"].as_str() == Some(crate::projects::MAIN_PROJECT)
        && entry["name"].as_str() == Some(crate::ext::MAIN_PROJECT_NAME)
        && blank(&entry["redmine"]["url"])
        && blank(&secrets[crate::projects::MAIN_PROJECT]["redmineApiKey"])
        && !env_redmine
}

/// id заглушки главного проекта, которую пора убрать из списка проектов (`GET /api/projects`): у
/// пользователя уже есть свой проект. Пока своего нет, заглушка остаётся — без неё панели некуда открыться.
pub(crate) fn hidden_placeholder(desk: &crate::Desk) -> Option<String> {
    let store = current_store(desk).ok()?;
    let secrets = read_secrets(&desk.paths.data_dir);
    let env_redmine = desk.env.var("REDMINE_URL").is_some_and(|u| !u.trim().is_empty());
    hidden_placeholder_in(&store, &secrets, env_redmine)
}

pub(super) fn hidden_placeholder_in(store: &Value, secrets: &Value, env_redmine: bool) -> Option<String> {
    let (stub, own): (Vec<&Value>, Vec<&Value>) = project_entries(store).partition(|p| placeholder_main(p, secrets, env_redmine));
    stub.first().filter(|_| !own.is_empty()).and_then(|p| p["id"].as_str()).map(str::to_string)
}

/// `GET /api/onboarding` — `{ "done": bool, "projects": n }`: пройден ли мастер первого запуска
/// (ставится через `POST /api/settings/app` `{ "onboarding.done": true }`) и сколько проектов завёл
/// пользователь (без заглушки [`placeholder_main`]). Без сканирования репозиториев.
pub(super) async fn route_onboarding(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let merged = config::load_merged(&desk.paths).unwrap_or_default();
    let store = current_store(&desk)?;
    let secrets = read_secrets(&desk.paths.data_dir);
    let env_redmine = desk.env.var("REDMINE_URL").is_some_and(|u| !u.trim().is_empty());
    let projects = project_entries(&store).filter(|p| !placeholder_main(p, &secrets, env_redmine)).count();
    Ok(Json(json!({ "done": merged["onboarding"]["done"].as_bool().unwrap_or(false), "projects": projects })).into_response())
}

/// `GET /api/lang` — `{ "lang": "ru"|"en", "setting": "ru"|"en"|null, "system": "ru"|"en" }`: язык панели,
/// выбор в настройках и язык системы (для подписи «как в системе»).
pub(super) async fn route_lang(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let merged = config::load_merged(&desk.paths).unwrap_or_default();
    let setting = merged["ui"]["lang"].as_str().and_then(crate::i18n::Lang::parse);
    Ok(Json(json!({ "lang": desk.config().lang, "setting": setting, "system": crate::i18n::system_lang(&*desk.env) })).into_response())
}

/// Общие ключи, которые читаются только при запуске: волт и корень репозиториев — у служб, собранных
/// при старте (`Obsidian`, `GitService`), удалённый доступ — порт, который слушает сервер.
const RESTART_APP_KEYS: [&str; 4] = ["vaultPath", "reposRoot", "remote.enabled", "remote.port"];

/// `POST /api/settings/app` — `{ "claude.model": "…", "remote.enabled": false, … }`; `null` — убрать ключ
/// из личного слоя (останется значение из `desk.config.json`). Модель и путь к claude действуют сразу
/// (конфиг собирается заново), [`RESTART_APP_KEYS`] — после перезапуска.
pub(super) async fn route_app(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes, desk.config().lang)?;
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
        let bad_lang = key == "ui.lang" && v.as_str().is_some_and(|s| crate::i18n::Lang::parse(s).is_none());
        if !ok || bad_lang {
            let lang = desk.config().lang;
            return Err(err(400, format!("{} {key}", lang.tr("Некорректное значение", "Invalid value"))));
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
    let lang_before = desk.config().lang;
    if desk.config().from_store {
        apply(&desk, validate(&desk, &store)?);
    }
    let lang = crate::i18n::resolve(after["ui.lang"].as_str(), &*desk.env);
    if desk.config().lang != lang {
        // Конфиг не из хранилища (старый `desk.config.json`) — язык подменяется отдельно.
        let mut cfg = (*desk.config()).clone();
        cfg.lang = lang;
        desk.set_config(cfg);
    }
    if lang != lang_before {
        desk.updater.set_lang(lang);
        desk.bus.emit(crate::types::DeskEvent::LangChanged { lang });
    }
    Ok(Json(view(&desk, &store)).into_response())
}
