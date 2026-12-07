//! Вкладка настроек «CLIProxy»: всё о локальном прокси — от установки до учёток.
//!
//! * Чтение (`GET /api/cliproxy/…`): состояние, конфиг, учётки, модели, журнал, проверка.
//! * Действия (`/api/cliproxy/admin/…`) — с ПК и с привязанного телефона: установка и
//!   обновление, запуск и автозапуск, конфиг, ключи, вход в учётки, провайдеры, проба модели.
//! * Пока владелец ничего не нажал, ничего не меняется: существующая установка, конфиг, ключи и
//!   юнит только показываются. Ключи наружу не отдаются никогда — только «задан / не задан».

pub mod bothub_sync;
pub mod core;
pub mod detect;
pub mod install;
pub mod launchd;
pub mod login;
pub mod mgmt;
pub mod proxy;
pub mod service;
pub mod watchdog;
pub mod yaml_edit;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use self::core::{generate_key, read_keys, redact, secrets, write_key, Ctx, CLIENT_KEY, MANAGEMENT_KEY};
use self::detect::Detected;
use self::mgmt::Api;
use crate::app::{ApiError, AppState};

type ApiResult = Result<Response, ApiError>;

fn err(e: anyhow::Error) -> ApiError {
    ApiError::new(500, format!("{e:#}"))
}

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::new(400, msg)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/cliproxy/status", get(status))
        .route("/api/cliproxy/config", get(config_get))
        .route("/api/cliproxy/accounts", get(accounts))
        .route("/api/cliproxy/providers", get(providers))
        .route("/api/cliproxy/models", get(models))
        .route("/api/cliproxy/image-models", get(image_models))
        .route("/api/cliproxy/logs", get(logs))
        .route("/api/cliproxy/diagnostics", get(diagnostics))
        .route("/api/cliproxy/admin/install", post(install_route))
        .route("/api/cliproxy/admin/service", post(service_route))
        .route("/api/cliproxy/admin/config", post(config_put))
        .route("/api/cliproxy/admin/keys", post(keys_route))
        .route("/api/cliproxy/admin/login", post(login_start))
        .route("/api/cliproxy/admin/login/{id}", get(login_view))
        .route("/api/cliproxy/admin/login/{id}/input", post(login_input))
        .route("/api/cliproxy/admin/login/{id}/cancel", post(login_cancel))
        .route("/api/cliproxy/admin/accounts/{name}", post(account_set).delete(account_delete))
        .route("/api/cliproxy/admin/accounts/{name}/proxy-test", post(account_proxy_test))
        .route("/api/cliproxy/admin/providers", post(provider_save))
        .route("/api/cliproxy/admin/providers/{name}", axum::routing::delete(provider_delete))
        .route("/api/cliproxy/admin/models/test", post(model_test))
        .route("/api/cliproxy/bothub-sync", get(bothub_sync_status))
        .route("/api/cliproxy/admin/bothub-sync", post(bothub_sync_run))
        .route("/api/cliproxy/admin/bothub-connect", post(bothub_connect))
}

/// Действия идут одно за другим: установка, запуск и правка конфига не пересекаются.
static ACTION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// ---------- состояние ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    #[serde(flatten)]
    detected: Detected,
    installed: bool,
    running: bool,
    latest: Option<install::Latest>,
    latest_error: Option<String>,
    update_available: bool,
    upstream: String,
}

async fn status(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let ctx = Ctx::from_desk(&desk);
    let fresh = q.get("fresh").is_some_and(|v| v == "1");
    Ok(Json(build_status(&ctx, fresh).await).into_response())
}

async fn build_status(ctx: &Ctx, fresh: bool) -> Status {
    let (d, latest) = tokio::join!(detect::detect(ctx), install::latest(ctx, fresh));
    let (latest, latest_error) = match latest {
        Ok(l) => (Some(l), None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    let update_available = matches!((&d.version, &latest), (Some(v), Some(l)) if install::newer(&l.version, v));
    Status {
        installed: d.binary.is_some(),
        running: d.running(),
        update_available,
        latest,
        latest_error,
        upstream: format!("https://github.com/{}", core::UPSTREAM_REPO),
        detected: d,
    }
}

// ---------- конфиг ----------

fn config_path(d: &Detected) -> Result<PathBuf, ApiError> {
    d.config.clone().ok_or_else(|| bad("Конфиг CLIProxy не найден"))
}

async fn config_get(State(desk): State<AppState>) -> ApiResult {
    let ctx = Ctx::from_desk(&desk);
    let d = detect::detect(&ctx).await;
    let Some(path) = d.config.clone().filter(|p| p.is_file()) else {
        return Ok(Json(json!({ "path": d.config, "exists": false })).into_response());
    };
    let text = std::fs::read_to_string(&path).map_err(|e| err(e.into()))?;
    let root = yaml_edit::parse(&text).map_err(err)?;
    Ok(Json(json!({
        "path": path,
        "exists": true,
        "layout": if yaml_edit::is_v8(&root) { "v8" } else { "legacy" },
        "fields": masked_fields(&root),
        "strategies": yaml_edit::STRATEGIES,
        "backups": backups(&path).len(),
    }))
    .into_response())
}

/// Поля конфига для показа: пароль общего прокси — `***`.
fn masked_fields(root: &serde_yaml::Value) -> serde_json::Map<String, Value> {
    let mut f = yaml_edit::read_fields(root);
    if let Some(Value::String(p)) = f.get_mut("proxyUrl") {
        *p = proxy::mask(p);
    }
    f
}

fn backups(path: &FsPath) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return vec![] };
    let prefix = format!("{}.bak-", name.to_string_lossy());
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

/// Записать конфиг: копия прежнего (`config.yaml.bak-ДАТА`, хранятся 5), проверка, атомарная замена.
pub fn write_config(path: &FsPath, new_text: &str) -> anyhow::Result<PathBuf> {
    yaml_edit::validate(new_text)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut backup = path.with_file_name(format!("{name}.bak-{stamp}"));
    let mut n = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{name}.bak-{stamp}-{n}"));
        n += 1;
    }
    let mode = std::fs::metadata(path).ok().map(|m| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode() & 0o777
        }
        #[cfg(not(unix))]
        {
            let _ = m;
            0o600
        }
    });
    if path.exists() {
        std::fs::copy(path, &backup)?;
        core::set_mode(&backup, 0o600)?;
    }
    crate::util::write_atomic_mode(path, new_text, mode.unwrap_or(0o600))?;
    let mut old = backups(path);
    while old.len() > 5 {
        let _ = std::fs::remove_file(old.remove(0));
    }
    Ok(backup)
}

#[derive(Deserialize)]
struct ConfigPut {
    fields: serde_json::Map<String, Value>,
    #[serde(default)]
    restart: bool,
}

async fn config_put(State(desk): State<AppState>, Json(mut body): Json<ConfigPut>) -> ApiResult {
    let _g = ACTION.lock().await;
    let ctx = Ctx::from_desk(&desk);
    let d = detect::detect(&ctx).await;
    let path = config_path(&d)?;
    let text = std::fs::read_to_string(&path).map_err(|e| bad(format!("Не прочитать {}: {e}", path.display())))?;
    // Общий прокси приходит с маской пароля, как его отдал GET: подставить сохранённый.
    if let Some(Value::String(p)) = body.fields.get_mut("proxyUrl") {
        if p.contains("***") {
            let old = yaml_edit::parse(&text).ok().and_then(|r| yaml_edit::read_fields(&r).get("proxyUrl").and_then(Value::as_str).map(str::to_string));
            *p = proxy::resolve(p, old.as_deref()).map_err(|e| bad(format!("{e:#}")))?;
        }
    }
    let out = yaml_edit::apply_fields(&text, &body.fields).map_err(|e| bad(format!("{e:#}")))?;
    if out == text {
        return Ok(Json(json!({ "ok": true, "message": "Без изменений" })).into_response());
    }
    let backup = write_config(&path, &out).map_err(err)?;
    tracing::info!("CLIProxy: конфиг {} изменён (копия {})", path.display(), backup.display());
    let mut message = format!("Сохранено, копия прежнего — {}", backup.file_name().unwrap_or_default().to_string_lossy());
    if body.restart && d.running() {
        let d2 = detect::detect(&ctx).await;
        match service::restart(&ctx, &d2).await {
            Ok(_) => {
                message.push_str(". Перезапущен");
                crate::models::refresh_after_start(&desk).await;
            }
            Err(e) => return Err(ApiError::new(500, format!("{message}. Перезапуск не удался: {e:#}"))),
        }
        // Новый порт: остальная панель (список моделей, сессии) должна ходить туда же.
        if let Ok(Some(old)) = self::core::align_base_url(&ctx, &detect::detect(&ctx).await) {
            message.push_str(&format!(". Адрес для панели обновлён (был {old})"));
        }
    }
    Ok(Json(json!({ "ok": true, "message": message })).into_response())
}

// ---------- ключи ----------

#[derive(Deserialize)]
struct KeysBody {
    which: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    generate: bool,
}

/// Задать ключ: в `keys.env` (0600) и в конфиг прокси. Ответ — только «задан».
pub async fn set_key(ctx: &Ctx, d: &Detected, which: &str, value: Option<&str>, generate: bool) -> anyhow::Result<String> {
    let (name, prefix) = match which {
        "client" => (CLIENT_KEY, "sk-slvs-"),
        "management" => (MANAGEMENT_KEY, "mg-slvs-"),
        _ => anyhow::bail!("Неизвестный ключ"),
    };
    let new = match (generate, value.map(str::trim).filter(|v| !v.is_empty())) {
        (true, _) => generate_key(prefix),
        (false, Some(v)) => v.to_string(),
        (false, None) => anyhow::bail!("Пустой ключ"),
    };
    if new.len() < 12 {
        anyhow::bail!("Ключ короче 12 символов");
    }
    let old = read_keys(ctx).get(name).cloned().filter(|v| !v.is_empty());
    let mut notes = Vec::new();
    // Сначала конфиг (проверка), затем keys.env — чтобы не остаться с ключом, которого прокси не знает.
    if let Some(path) = d.config.as_ref().filter(|p| p.is_file()) {
        let text = std::fs::read_to_string(path)?;
        let out = match which {
            "client" => yaml_edit::replace_client_key(&text, old.as_deref(), &new)?,
            _ => yaml_edit::set_secret(&text, &new)?,
        };
        write_config(path, &out)?;
        notes.push("записан в конфиг прокси".to_string());
    } else {
        notes.push("конфига прокси нет — только keys.env".to_string());
    }
    write_key(ctx, name, &new)?;
    if ctx.env_keys.get(name).copied().unwrap_or(false) {
        notes.push(format!("но панель берёт {name} из своего окружения — уберите переменную, чтобы действовал новый"));
    }
    tracing::info!("CLIProxy: ключ {name} {}", if generate { "сгенерирован" } else { "задан" });
    Ok(format!("Ключ задан: keys.env, {}. Чтобы прокси принял его, перезапустите CLIProxy", notes.join(", ")))
}

async fn keys_route(State(desk): State<AppState>, Json(b): Json<KeysBody>) -> ApiResult {
    let _g = ACTION.lock().await;
    let ctx = Ctx::from_desk(&desk);
    let d = detect::detect(&ctx).await;
    let msg = set_key(&ctx, &d, &b.which, b.value.as_deref(), b.generate).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true, "message": msg })).into_response())
}

// ---------- установка и служба ----------

async fn install_route(State(desk): State<AppState>) -> ApiResult {
    let _g = ACTION.lock().await;
    let ctx = Ctx::from_desk(&desk);
    let d = detect::detect(&ctx).await;
    let r = install::install(&ctx, &d).await.map_err(err)?;
    let _ = install::latest(&ctx, true).await;
    crate::models::refresh_after_start(&desk).await;
    Ok(Json(r).into_response())
}

#[derive(Deserialize)]
struct ServiceBody {
    action: String,
    #[serde(default)]
    unit: Option<String>,
}

async fn service_route(State(desk): State<AppState>, Json(b): Json<ServiceBody>) -> ApiResult {
    let _g = ACTION.lock().await;
    let ctx = Ctx::from_desk(&desk);
    let d = detect::detect(&ctx).await;
    let msg = match b.action.as_str() {
        "start" => service::start(&ctx, &d).await,
        "stop" => service::stop(&ctx, &d).await.map(|_| "Остановлен".into()),
        "restart" => service::restart(&ctx, &d).await,
        "enable" => service::enable(&ctx, &d).await,
        "disable" => service::disable(&ctx, &d).await,
        "adopt" => service::adopt(&ctx, &d, b.unit.as_deref().unwrap_or_default()),
        _ => return Err(bad("Неизвестное действие")),
    }
    .map_err(err)?;
    if matches!(b.action.as_str(), "start" | "restart" | "stop") {
        // Остановленный вручную сторож не поднимает (`watchdog.rs`) — до «Запустить».
        let mut st = self::core::AdminState::load(&ctx);
        let stopped = b.action == "stop";
        if st.stopped_by_user != stopped {
            st.stopped_by_user = stopped;
            st.save(&ctx).map_err(err)?;
        }
        crate::models::refresh_after_start(&desk).await;
    }
    Ok(Json(json!({ "ok": true, "message": msg })).into_response())
}

// ---------- учётки, провайдеры, модели ----------

async fn api_ctx(desk: &AppState) -> (Ctx, Detected) {
    let ctx = Ctx::from_desk(desk);
    let d = detect::detect(&ctx).await;
    (ctx, d)
}

/// Не подключено (не установлен или не запущен) — тихий ответ, не ошибка.
fn quiet(d: &Detected) -> Option<Response> {
    if !d.reachable {
        let why = if d.binary.is_none() { "CLIProxy не установлен" } else { "CLIProxy не запущен" };
        return Some(Json(json!({ "connected": false, "reason": why })).into_response());
    }
    None
}

async fn accounts(State(desk): State<AppState>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    if let Some(r) = quiet(&d) {
        return Ok(r);
    }
    let api = Api::new(&ctx, &d.base_url);
    if api.management_key.is_none() {
        return Ok(Json(json!({ "connected": false, "reason": "Нет ключа управления" })).into_response());
    }
    match mgmt::accounts(&api).await {
        Ok(a) => Ok(Json(json!({ "connected": true, "accounts": a })).into_response()),
        Err(e) => Ok(Json(json!({ "connected": true, "error": format!("{e:#}"), "accounts": [] })).into_response()),
    }
}

/// `{disabled}` — выключить или включить учётку; `{proxyUrl}` — свой прокси учётки
/// (пусто — общий из конфига, `direct` — без прокси).
async fn account_set(State(desk): State<AppState>, Path(name): Path<String>, Json(b): Json<Value>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    let api = Api::new(&ctx, &d.base_url);
    if let Some(p) = b.get("proxyUrl") {
        let input = match p {
            Value::Null => "",
            Value::String(s) => s.as_str(),
            _ => return Err(bad("proxyUrl — строка")),
        };
        // Формат — до обращения к CLIProxy, чтобы ошибка была понятной и без сети.
        if !input.contains("***") {
            proxy::normalize(input).map_err(|e| bad(format!("{e:#}")))?;
        }
        let _g = ACTION.lock().await;
        let saved = mgmt::set_account_proxy(&api, &name, input).await.map_err(|e| {
            let msg = proxy::scrub(&format!("{e:#}"), input.trim());
            if msg.contains("маска пароля") { bad(msg) } else { ApiError::new(500, msg) }
        })?;
        return Ok(Json(json!({ "ok": true, "proxyUrl": saved, "proxyHost": saved.as_deref().and_then(proxy::host) })).into_response());
    }
    let disabled = b.get("disabled").and_then(Value::as_bool).ok_or_else(|| bad("Нужно disabled или proxyUrl"))?;
    mgmt::set_account_disabled(&api, &name, disabled).await.map_err(err)?;
    Ok(Json(json!({ "ok": true })).into_response())
}

/// «Проверить» прокси учётки: запрос через него к адресу провайдера. В теле можно передать
/// несохранённый `proxyUrl` из поля; без него — сохранённый. Пусто — общий прокси конфига.
async fn account_proxy_test(State(desk): State<AppState>, Path(name): Path<String>, body: Option<Json<Value>>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    let api = Api::new(&ctx, &d.base_url);
    let cur = mgmt::account_proxy(&api, &name).await.map_err(err)?;
    let stored = Some(cur.raw.as_str()).filter(|r| !r.is_empty());
    let input = body.as_ref().and_then(|b| b.get("proxyUrl")).and_then(Value::as_str);
    let mut proxy_url = match input {
        Some(i) => proxy::resolve(i, stored).map_err(|e| bad(format!("{e:#}")))?,
        None => cur.raw.clone(),
    };
    let mut shared = false;
    if proxy_url.is_empty() {
        shared = true;
        proxy_url = global_proxy(&d);
    }
    let target = proxy::target_for(&cur.account.provider, cur.account.base_url.as_deref());
    let r = proxy::check(&proxy_url, &target, Duration::from_secs(15)).await;
    tracing::info!("CLIProxy: проверка прокси учётки {name} через {} — {}", r.via, if r.ok { format!("{} мс", r.ms) } else { r.error.clone().unwrap_or_default() });
    let mut v = serde_json::to_value(&r).map_err(|e| err(e.into()))?;
    v["shared"] = shared.into();
    Ok(Json(v).into_response())
}

/// Общий `proxy-url` из конфига CLIProxy (пусто — нет).
fn global_proxy(d: &Detected) -> String {
    d.config
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| yaml_edit::parse(&t).ok())
        .and_then(|r| yaml_edit::read_fields(&r).get("proxyUrl").and_then(Value::as_str).map(str::to_string))
        .and_then(|p| proxy::normalize(&p).ok())
        .unwrap_or_default()
}

async fn account_delete(State(desk): State<AppState>, Path(name): Path<String>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    mgmt::delete_account(&Api::new(&ctx, &d.base_url), &name).await.map_err(err)?;
    Ok(Json(json!({ "ok": true })).into_response())
}

async fn providers(State(desk): State<AppState>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    if let Some(r) = quiet(&d) {
        return Ok(r);
    }
    let api = Api::new(&ctx, &d.base_url);
    if api.management_key.is_none() {
        return Ok(Json(json!({ "connected": false, "reason": "Нет ключа управления" })).into_response());
    }
    match mgmt::providers(&api).await {
        Ok(p) => Ok(Json(json!({ "connected": true, "providers": p })).into_response()),
        Err(e) => Ok(Json(json!({ "connected": true, "error": format!("{e:#}"), "providers": [] })).into_response()),
    }
}

async fn provider_save(State(desk): State<AppState>, Json(b): Json<mgmt::ProviderEdit>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    mgmt::save_provider(&Api::new(&ctx, &d.base_url), &b).await.map_err(|e| bad(format!("{e:#}")))?;
    models_after_provider_change(&desk);
    Ok(Json(json!({ "ok": true })).into_response())
}

async fn provider_delete(State(desk): State<AppState>, Path(name): Path<String>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    mgmt::delete_provider(&Api::new(&ctx, &d.base_url), &name).await.map_err(err)?;
    models_after_provider_change(&desk);
    Ok(Json(json!({ "ok": true })).into_response())
}

/// Провайдер (в том числе ключ BotHub в его форме) записан: CLIProxy перечитает конфиг сам —
/// список моделей перечитывается в фоне, фронт получает `models-changed`.
fn models_after_provider_change(desk: &AppState) {
    let desk = desk.clone();
    tokio::spawn(async move { crate::models::refresh_after_start(&desk).await });
}

async fn models(State(desk): State<AppState>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    if let Some(r) = quiet(&d) {
        return Ok(r);
    }
    let api = Api::new(&ctx, &d.base_url);
    let (m, image) = tokio::join!(mgmt::models(&api), mgmt::providers(&api));
    // Модели изображений — из конфига провайдеров (`image: true`), а не из `/v1/models`.
    let image = image.map(|p| mgmt::image_models(&p)).unwrap_or_default();
    match m {
        Ok(m) => Ok(Json(json!({ "connected": true, "models": m, "image": image })).into_response()),
        Err(e) => Ok(Json(json!({ "connected": true, "error": format!("{e:#}"), "image": image })).into_response()),
    }
}

/// Модели изображений шлюза (`bothub/<модель>` и другие провайдеры с `image: true`) — для MCP и
/// списков выбора: `{connected, models: [...], error?}`. Клиентский ключ CLIProxy не нужен.
async fn image_models(State(desk): State<AppState>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    if let Some(r) = quiet(&d) {
        return Ok(r);
    }
    match mgmt::providers(&Api::new(&ctx, &d.base_url)).await {
        Ok(p) => Ok(Json(json!({ "connected": true, "models": mgmt::image_models(&p) })).into_response()),
        Err(e) => Ok(Json(json!({ "connected": true, "models": [], "error": format!("{e:#}") })).into_response()),
    }
}

/// Автодобавление моделей Bothub: учёт панели и последняя сверка (ключей здесь нет).
async fn bothub_sync_status(State(desk): State<AppState>) -> ApiResult {
    let l = bothub_sync::load(&desk.paths.data_dir);
    Ok(Json(json!({
        "auto": l.auto,
        "rejected": l.rejected,
        "imageAuto": l.image_auto,
        "imageRejected": l.image_rejected,
        "last": l.last,
        "limit": crate::models::BOTHUB.limit,
        "imageLimit": crate::models::IMAGE_LIMIT,
        "everyHours": bothub_sync::EVERY.as_secs() / 3600
    }))
    .into_response())
}

/// «Синхронизировать сейчас»; `dry: true` — только показать, что изменилось бы.
async fn bothub_sync_run(State(desk): State<AppState>, body: Option<Json<Value>>) -> ApiResult {
    let dry = body.as_ref().and_then(|b| b.get("dry")).and_then(Value::as_bool).unwrap_or(false);
    Ok(Json(bothub_sync::run(&desk, "manual", dry).await).into_response())
}

/// «Подключить» в карточке BotHub: ключ API → проверка → keys.env → провайдер `bothub` → модели.
async fn bothub_connect(State(desk): State<AppState>, Json(b): Json<Value>) -> ApiResult {
    let _g = ACTION.lock().await;
    let key = b.get("apiKey").and_then(Value::as_str).unwrap_or_default();
    match bothub_sync::connect(&desk, key).await {
        Ok(c) => {
            if c.warning {
                tracing::warn!("BotHub: {}", c.summary);
            }
            let mut v = serde_json::to_value(&c).map_err(anyhow::Error::from)?;
            v["ok"] = true.into();
            Ok(Json(v).into_response())
        }
        Err(e) => {
            tracing::warn!("BotHub: «Подключить» не прошло [{}]: {}", e.code, e.message);
            Err(ApiError::with(e.status, json!({ "error": e.message, "code": e.code })))
        }
    }
}

async fn model_test(State(desk): State<AppState>, Json(b): Json<Value>) -> ApiResult {
    let model = b.get("model").and_then(Value::as_str).filter(|m| !m.trim().is_empty()).ok_or_else(|| bad("Нужна модель"))?.trim().to_string();
    let (ctx, d) = api_ctx(&desk).await;
    let r = mgmt::test_model(&Api::new(&ctx, &d.base_url), &model).await.map_err(err)?;
    Ok(Json(r).into_response())
}

// ---------- вход ----------

#[derive(Deserialize)]
struct LoginBody {
    flag: String,
}

async fn login_start(State(desk): State<AppState>, Json(b): Json<LoginBody>) -> ApiResult {
    let (_, d) = api_ctx(&desk).await;
    let bin = d.binary.clone().ok_or_else(|| bad("CLIProxy не установлен"))?;
    login::check_flag(&b.flag, &d.login_flags).map_err(|e| bad(format!("{e:#}")))?;
    let v = login::start(&bin, d.config.as_deref().filter(|c| c.is_file()), &b.flag, true).await.map_err(err)?;
    Ok(Json(v).into_response())
}

async fn login_view(Path(id): Path<String>) -> ApiResult {
    Ok(Json(login::view(&id).await.map_err(|e| ApiError::new(404, format!("{e:#}")))?).into_response())
}

async fn login_input(Path(id): Path<String>, Json(b): Json<Value>) -> ApiResult {
    let text = b.get("text").and_then(Value::as_str).unwrap_or_default();
    login::input(&id, text).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!({ "ok": true })).into_response())
}

async fn login_cancel(Path(id): Path<String>) -> ApiResult {
    login::cancel(&id).await.map_err(err)?;
    Ok(Json(json!({ "ok": true })).into_response())
}

// ---------- журнал ----------

/// Хвост журнала: управляющий API, иначе journalctl юнита, иначе файл процесса панели.
pub async fn read_log(ctx: &Ctx, d: &Detected, lines: usize) -> (String, Vec<String>) {
    if d.reachable {
        let api = Api::new(ctx, &d.base_url);
        if api.management_key.is_some() {
            if let Ok(l) = mgmt::log_lines(&api, lines).await {
                if !l.is_empty() {
                    return ("управляющий API".into(), l);
                }
            }
        }
    }
    if let Some(u) = d.units.iter().find(|u| u.managed).or(d.units.first()).filter(|_| d.systemd) {
        if let Ok(o) = ctx.run("journalctl", &["--user", "-u", &u.name, "-n", &lines.to_string(), "--no-pager", "-o", "short-iso"], Duration::from_secs(8)).await {
            if o.ok() {
                return (format!("journalctl --user -u {}", u.name), o.stdout.lines().map(str::to_string).collect());
            }
        }
    }
    let file = ctx.supervised_log();
    if let Ok(t) = std::fs::read_to_string(&file) {
        let all: Vec<String> = t.lines().map(str::to_string).collect();
        return (file.display().to_string(), all[all.len().saturating_sub(lines)..].to_vec());
    }
    ("нет журнала".into(), vec![])
}

async fn logs(State(desk): State<AppState>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    let n = q.get("lines").and_then(|v| v.parse().ok()).unwrap_or(300usize).clamp(10, 2000);
    let filter = q.get("q").map(|s| s.to_lowercase()).filter(|s| !s.is_empty());
    let (source, lines) = read_log(&ctx, &d, n).await;
    let config_text = d.config.as_ref().and_then(|c| std::fs::read_to_string(c).ok());
    let secrets = secrets(&ctx, config_text.as_deref());
    let lines: Vec<String> = lines.into_iter().map(|l| redact(&l, &secrets)).filter(|l| filter.as_ref().is_none_or(|f| l.to_lowercase().contains(f))).collect();
    Ok(Json(json!({ "source": source, "lines": lines })).into_response())
}

// ---------- проверка ----------

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: &'static str,
    pub label: String,
    /// ok, warn, fail, off (не подключено — серым).
    pub state: &'static str,
    pub detail: String,
}

fn check(id: &'static str, label: &str, state: &'static str, detail: impl Into<String>) -> Check {
    Check { id, label: label.into(), state, detail: detail.into() }
}

pub async fn run_checks(ctx: &Ctx, d: &Detected, health: &[crate::provider_health::Mark]) -> Vec<Check> {
    let mut out = Vec::new();
    let Some(bin) = &d.binary else {
        out.push(check("binary", "Программа", "off", "не установлена — «Установить» выше"));
        return out;
    };
    out.push(match &d.version {
        Some(v) => check("binary", "Программа", "ok", format!("{} · {v}", bin.display())),
        None => check("binary", "Программа", "fail", format!("{} не отвечает на -h", bin.display())),
    });
    out.push(match (&d.config, d.config_exists, &d.config_error) {
        (_, true, Some(e)) => check("config", "Конфиг", "fail", e.clone()),
        (Some(c), true, None) => check("config", "Конфиг", "ok", c.display().to_string()),
        _ => check("config", "Конфиг", "warn", "не найден"),
    });
    out.push(match d.managed_unit().or(d.units.first()) {
        Some(u) => {
            let mut parts = vec![u.name.clone()];
            parts.extend(u.active.clone());
            parts.extend(u.enabled.clone());
            if !u.managed {
                parts.push("панель им не управляет".into());
            }
            let state = if u.active.as_deref() == Some("active") { "ok" } else if d.systemd { "warn" } else { "off" };
            check("service", "Служба", state, parts.join(" · "))
        }
        None if !d.systemd => check("service", "Служба", "off", "systemd пользователя нет — панель запускает процесс сама"),
        None => check("service", "Служба", "off", "автозапуск не настроен"),
    });
    out.push(match &d.process {
        Some(p) => check("process", "Процесс", "ok", format!("pid {}{}", p.pid, if p.supervised { " · запущен панелью" } else { "" })),
        None => check("process", "Процесс", "warn", "не запущен"),
    });
    out.push(if d.reachable { check("port", "Порт", "ok", format!("{}:{} открыт", d.host, d.port)) } else { check("port", "Порт", "fail", format!("{} не отвечает", d.base_url)) });
    let ck = &d.client_key;
    out.push(match (ck.in_file || ck.in_env, d.client_key_in_config) {
        (false, _) => check("client-key", "Клиентский ключ", "fail", "не задан — сессии не пройдут через прокси"),
        (true, Some(false)) => check("client-key", "Клиентский ключ", "fail", "задан, но его нет в api-keys конфига"),
        (true, _) => check("client-key", "Клиентский ключ", "ok", if ck.in_env { "задан (из окружения панели)" } else { "задан" }),
    });
    let mk = &d.management_key;
    out.push(if mk.in_file || mk.in_env {
        check("management-key", "Ключ управления", "ok", "задан")
    } else {
        check("management-key", "Ключ управления", "off", "не задан — лимиты и учётки не видны")
    });
    if !d.reachable {
        return out;
    }
    let api = Api::new(ctx, &d.base_url);
    out.push(match mgmt::models(&api).await {
        Ok(m) => check("models", "/v1/models", if m.total > 0 { "ok" } else { "warn" }, format!("{} моделей · {}", m.total, m.groups.keys().cloned().collect::<Vec<_>>().join(", "))),
        Err(e) => check("models", "/v1/models", "fail", format!("{e:#}")),
    });
    if api.management_key.is_some() {
        out.push(match mgmt::accounts(&api).await {
            Ok(a) => {
                // Учётки — файлы OAuth; ключи API из конфига здесь не считаются.
                let a: Vec<_> = a.into_iter().filter(|x| x.kind == "oauth").collect();
                let bad = a.iter().filter(|x| x.disabled || x.unavailable).count();
                check("management", "Управляющий API", if bad > 0 { "warn" } else { "ok" }, format!("учёток {}{}", a.len(), if bad > 0 { format!(", недоступно {bad}") } else { String::new() }))
            }
            Err(e) => check("management", "Управляющий API", "fail", format!("{e:#}")),
        });
    }
    if health.is_empty() {
        out.push(check("providers", "Провайдеры", "ok", "отметок «исчерпан» нет"));
    }
    for m in health {
        out.push(check("providers", &format!("Провайдер {}", m.info.label), "warn", m.short()));
    }
    out
}

async fn diagnostics(State(desk): State<AppState>) -> ApiResult {
    let (ctx, d) = api_ctx(&desk).await;
    let checks = run_checks(&ctx, &d, &desk.provider_health.all()).await;
    Ok(Json(json!({ "checks": checks })).into_response())
}

