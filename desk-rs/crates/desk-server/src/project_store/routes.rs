use super::*;

/// `GET /api/settings/projects`
pub(super) async fn route_list(State(desk): State<AppState>) -> Result<Response, ApiError> {
    let store = current_store(&desk)?;
    Ok(Json(view(&desk, &store)).into_response())
}

pub(super) fn body(bytes: &Bytes) -> Result<Value, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| err(400, format!("Некорректный JSON: {e}")))
}

/// `PUT /api/settings/projects/:pid` — запись проекта целиком (неизвестные странице ключи остаются).
pub(super) async fn route_put(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let incoming = body(&bytes)?;
    let Some(incoming) = incoming.as_object() else { return Err(err(400, "Нужен объект настроек проекта")) };
    let _lock = store_lock();
    let mut store = current_store(&desk)?;
    let list = projects_mut(&mut store)?;
    let Some(entry) = list.iter_mut().find(|p| p["id"].as_str() == Some(&pid)) else {
        return Err(err(404, format!("Нет проекта «{pid}»")));
    };
    let obj = entry.as_object_mut().ok_or_else(|| err(500, "Хранилище повреждено"))?;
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
        return Err(err(400, "У проекта должно быть название"));
    }
    let cfg = validate(&desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(|e| err(500, format!("Не сохранить настройки: {e:#}")))?;
    apply(&desk, cfg);
    tracing::info!("настройки проекта {pid} сохранены и применены");
    Ok(Json(view(&desk, &store)).into_response())
}

/// `POST /api/settings/projects` — новый проект `{ id, name }`: git `ask`, без автономии, без Redmine.
pub(super) async fn route_create(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes)?;
    if b.get("source").is_some_and(|s| !s.is_null()) {
        return create_from_source(&desk, &b).await;
    }
    let id = b["id"].as_str().unwrap_or("").trim().to_string();
    let name = b["name"].as_str().unwrap_or("").trim().to_string();
    if !config::valid_project_id(&id) {
        return Err(err(400, "id проекта: латиница в нижнем регистре, цифры и «-», до 40 знаков"));
    }
    if name.is_empty() {
        return Err(err(400, "У проекта должно быть название"));
    }
    let _lock = store_lock();
    let mut store = current_store(&desk)?;
    if has_project(&store, &id) {
        return Err(err(409, format!("Проект «{id}» уже есть")));
    }
    let list = projects_mut(&mut store)?;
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
async fn create_from_source(desk: &crate::Desk, b: &Value) -> Result<Response, ApiError> {
    let taken: Vec<String> = project_entries(&current_store(desk)?).filter_map(|p| p["id"].as_str().map(String::from)).collect();
    // Клонирование — без блокировки хранилища; запись — под ней, по свежему хранилищу.
    let new = crate::project_source::build(b, &desk.env.home(), &taken).await?;
    let id = new.entry["id"].as_str().unwrap_or_default().to_string();
    let _lock = store_lock();
    let mut store = current_store(desk)?;
    if has_project(&store, &id) {
        return Err(err(409, format!("Проект «{id}» уже есть")));
    }
    let list = projects_mut(&mut store)?;
    list.push(new.entry);
    validate(desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(internal)?;
    if let Some((name, value)) = new.secret {
        set_secret(&desk.paths.data_dir, &id, name, &value).map_err(|e| err(500, format!("Проект создан, но токен не сохранён: {e:#}")))?;
    }
    // Токен клонирования входит в конфиг проекта — собрать конфиг уже с ним.
    apply(desk, validate(desk, &store)?);
    tracing::info!("проект {id} создан в настройках из источника и работает");
    Ok(Json(view(desk, &store)).into_response())
}

/// `DELETE /api/settings/projects/:pid` — убрать проект из настроек. Файлы на диске не трогаются.
pub(super) async fn route_delete(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>) -> Result<Response, ApiError> {
    let lock = store_lock();
    let mut store = current_store(&desk)?;
    let list = projects_mut(&mut store)?;
    let before = list.len();
    list.retain(|p| p["id"].as_str() != Some(&pid));
    if list.len() == before {
        return Err(err(404, format!("Нет проекта «{pid}»")));
    }
    if list.is_empty() {
        return Err(err(400, "Последний проект удалить нельзя"));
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
    let b = body(&bytes)?;
    let ids: Vec<String> = b["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    let _lock = store_lock();
    let mut store = current_store(&desk)?;
    let list = projects_mut(&mut store)?;
    list.sort_by_key(|p| ids.iter().position(|i| Some(i.as_str()) == p["id"].as_str()).unwrap_or(usize::MAX));
    let cfg = validate(&desk, &store)?;
    save_store(&desk.paths.data_dir, &store).map_err(internal)?;
    apply(&desk, cfg);
    Ok(Json(view(&desk, &store)).into_response())
}

/// `POST /api/settings/projects/:pid/secrets` — `{ "redmineApiKey": "…" }` задать, `null` — убрать.
/// Значения назад не отдаются: только «задан»/«не задан».
pub(super) async fn route_secrets(State(desk): State<AppState>, UrlPath(pid): UrlPath<String>, bytes: Bytes) -> Result<Response, ApiError> {
    let b = body(&bytes)?;
    let _lock = store_lock();
    let store = current_store(&desk)?;
    if !has_project(&store, &pid) {
        return Err(err(404, format!("Нет проекта «{pid}»")));
    }
    let mut secrets = read_secrets(&desk.paths.data_dir);
    let all = secrets.as_object_mut().ok_or_else(|| err(500, "Секреты повреждены"))?;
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
        .merge(crate::board::selfproj::routes())
        .merge(crate::board::style::routes())
}
