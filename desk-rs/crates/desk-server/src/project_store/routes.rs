use super::*;

/// `GET /api/settings/projects`
pub(super) async fn route_list(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let store = current_store(&desk)?;
    Ok(Json(view(&desk, &store)).into_response())
}

pub(super) fn body(bytes: &Bytes, lang: Lang) -> Result<Value, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| err(400, format!("{}: {e}", lang.tr("Некорректный JSON", "Invalid JSON"))))
}

/// «Нет проекта «id»».
fn no_project(lang: Lang, id: &str) -> ApiError {
    err(
        404,
        match lang {
            Lang::Ru => format!("Нет проекта «{id}»"),
            Lang::En => format!("No project \"{id}\""),
        },
    )
}

/// «Проект «id» уже есть».
fn project_exists(lang: Lang, id: &str) -> ApiError {
    err(
        409,
        match lang {
            Lang::Ru => format!("Проект «{id}» уже есть"),
            Lang::En => format!("Project \"{id}\" already exists"),
        },
    )
}

fn name_required(lang: Lang) -> ApiError {
    err(400, lang.tr("У проекта должно быть название", "The project needs a name"))
}

/// `PUT /api/settings/projects/:pid` — запись проекта целиком (неизвестные странице ключи остаются).
pub(super) async fn route_put(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let lang = desk.config().lang;
    let incoming = body(&bytes, lang)?;
    let Some(incoming) = incoming.as_object() else { return Err(err(400, lang.tr("Нужен объект настроек проекта", "Project settings object expected"))) };
    let _lock = store_lock();
    let mut store = current_store(&desk)?;
    let list = projects_mut(&mut store, lang)?;
    let Some(entry) = list.iter_mut().find(|p| p["id"].as_str() == Some(&pid)) else {
        return Err(no_project(lang, &pid));
    };
    let obj = entry.as_object_mut().ok_or_else(|| err(500, store_damaged(lang)))?;
    for (k, v) in incoming {
        if matches!(k.as_str(), "id" | "secrets" | "running" | "foundRepos") {
            continue;
        }
        if v.is_null() {
            obj.remove(k);
        } else {
            obj.insert(k.clone(), v.clone());
        }
    }
    strip_secret_fields(obj);
    if obj.get("name").and_then(Value::as_str).is_none_or(|n| n.trim().is_empty()) {
        return Err(name_required(lang));
    }
    let cfg = validate(&desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(|e| err(500, format!("{}: {e:#}", lang.tr("Не сохранить настройки", "Could not save settings"))))?;
    apply(&desk, cfg);
    tracing::info!("настройки проекта {pid} сохранены и применены");
    Ok(Json(view(&desk, &store)).into_response())
}

/// `POST /api/settings/projects` — новый проект `{ id, name }`: git `ask`, без автономии, без Redmine.
pub(super) async fn route_create(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let lang = desk.config().lang;
    let b = body(&bytes, lang)?;
    if b.get("source").is_some_and(|s| !s.is_null()) {
        return create_from_source(&desk, &b, lang).await;
    }
    let id = b["id"].as_str().unwrap_or("").trim().to_string();
    let name = b["name"].as_str().unwrap_or("").trim().to_string();
    if !config::valid_project_id(&id) {
        return Err(err(
            400,
            lang.tr("id проекта: латиница в нижнем регистре, цифры и «-», до 40 знаков", "Project id: lowercase Latin letters, digits and \"-\", up to 40 characters"),
        ));
    }
    if name.is_empty() {
        return Err(name_required(lang));
    }
    let _lock = store_lock();
    let mut store = current_store(&desk)?;
    if has_project(&store, &id) {
        return Err(project_exists(lang, &id));
    }
    let list = projects_mut(&mut store, lang)?;
    let mut entry = json!({ "id": id, "name": name, "repos": [], "git": "ask", "autonomy": "ask", "mcpPerTask": crate::board::mcp_pick::AUTO });
    if let Some(cwd) = b["cwd"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        entry["claude"] = json!({ "cwd": cwd });
    }
    list.push(entry);
    let cfg = validate(&desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(internal)?;
    apply(&desk, cfg);
    tracing::info!("проект {id} создан в настройках и работает");
    Ok(Json(view(&desk, &store)).into_response())
}

/// Новый проект из папки или ссылки GitHub/GitLab (клонирование — `project_source.rs`).
async fn create_from_source(desk: &crate::Desk, b: &Value, lang: Lang) -> Result<Response, ApiError> {
    let taken: Vec<String> = project_entries(&current_store(desk)?).filter_map(|p| p["id"].as_str().map(String::from)).collect();
    // Клонирование — без блокировки хранилища; запись — под ней, по свежему хранилищу.
    let new = crate::project_source::build(b, &desk.env.home(), &taken).await?;
    let id = new.entry["id"].as_str().unwrap_or_default().to_string();
    let _lock = store_lock();
    let mut store = current_store(desk)?;
    if has_project(&store, &id) {
        return Err(project_exists(lang, &id));
    }
    let list = projects_mut(&mut store, lang)?;
    list.push(new.entry);
    validate(desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(internal)?;
    if let Some((name, value)) = new.secret {
        set_secret(&desk.paths.data_dir, &id, name, &value).map_err(|e| err(500, format!("{}: {e:#}", lang.tr("Проект создан, но токен не сохранён", "Project created, but the token was not saved"))))?;
    }
    // Токен клонирования входит в конфиг проекта — собрать конфиг уже с ним.
    apply(desk, validate(desk, &store)?);
    tracing::info!("проект {id} создан в настройках из источника и работает");
    Ok(Json(view(desk, &store)).into_response())
}

/// `DELETE /api/settings/projects/:pid` — убрать проект из настроек. Файлы на диске не трогаются.
pub(super) async fn route_delete(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    let lang = desk.config().lang;
    let lock = store_lock();
    let mut store = current_store(&desk)?;
    let list = projects_mut(&mut store, lang)?;
    let before = list.len();
    list.retain(|p| p["id"].as_str() != Some(&pid));
    if list.len() == before {
        return Err(no_project(lang, &pid));
    }
    if list.is_empty() {
        return Err(err(400, lang.tr("Последний проект удалить нельзя", "The last project cannot be removed")));
    }
    let cfg = validate(&desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(internal)?;
    let mut secrets = read_secrets(&desk.paths.data_dir);
    if secrets.as_object_mut().and_then(|o| o.remove(&pid)).is_some() {
        save_secrets(&desk.paths.data_dir, &secrets).map_err(internal)?;
    }
    apply(&desk, cfg);
    drop(lock);
    // Сессии убранного проекта (куратор, задачи, чаты) — закрыть: проекта больше нет.
    crate::desk::close_project_sessions(&desk, &pid).await;
    tracing::info!("проект {pid} убран из настроек (файлы не тронуты), его сессии закрыты");
    Ok(Json(view(&desk, &store)).into_response())
}

/// `POST /api/settings/projects/order` — `{ ids: [...] }`: порядок проектов (первый — главный).
pub(super) async fn route_order(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let lang = desk.config().lang;
    let b = body(&bytes, lang)?;
    let ids: Vec<String> = b["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    let _lock = store_lock();
    let mut store = current_store(&desk)?;
    let list = projects_mut(&mut store, lang)?;
    list.sort_by_key(|p| ids.iter().position(|i| Some(i.as_str()) == p["id"].as_str()).unwrap_or(usize::MAX));
    let cfg = validate(&desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(internal)?;
    apply(&desk, cfg);
    Ok(Json(view(&desk, &store)).into_response())
}

/// `POST /api/settings/projects/:pid/secrets` — `{ "redmineApiKey": "…" }` задать, `null` — убрать.
/// Значения назад не отдаются: только «задан»/«не задан».
pub(super) async fn route_secrets(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let lang = desk.config().lang;
    let b = body(&bytes, lang)?;
    let _lock = store_lock();
    let store = current_store(&desk)?;
    if !has_project(&store, &pid) {
        return Err(no_project(lang, &pid));
    }
    let mut secrets = read_secrets(&desk.paths.data_dir);
    let all = secrets.as_object_mut().ok_or_else(|| err(500, lang.tr("Секреты повреждены", "Secrets are damaged")))?;
    let mine = all.entry(pid.clone()).or_insert_with(|| json!({}));
    for k in SECRET_KEYS {
        match b.get(k) {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                mine[k] = json!(s.trim());
            }
            Some(Value::Null) => {
                if let Some(o) = mine.as_object_mut() {
                    o.remove(k);
                }
            }
            _ => {}
        }
    }
    save_secrets(&desk.paths.data_dir, &secrets).map_err(internal)?;
    // Токены входят в конфиг (GitHub/GitLab, Redmine) — собрать его заново, как после правки проекта.
    if let Ok(cfg) = validate(&desk, &store) {
        apply(&desk, cfg);
    }
    tracing::info!("секреты проекта {pid} обновлены");
    // Ключ Redmine этого проекта — со следующего запроса (без перезапуска).
    if let Some(r) = desk.redmine_for(&pid) {
        r.set_config_key(secrets[&pid]["redmineApiKey"].as_str().map(String::from));
    }
    Ok(Json(json!({ "ok": true, "secrets": secret_flags(&secrets, &pid) })).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/settings/projects", get(route_list).post(route_create))
        .route("/api/settings/projects/order", post(route_order))
        .route("/api/settings/projects/{pid}", axum::routing::put(route_put).delete(route_delete))
        .route("/api/settings/projects/{pid}/secrets", post(route_secrets))
        .route("/api/settings/app", post(route_app))
        .route("/api/onboarding", get(route_onboarding))
        .route("/api/lang", get(route_lang))
        .merge(crate::board::selfproj::routes())
        .merge(crate::board::style::routes())
}
