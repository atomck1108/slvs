use std::sync::Mutex;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::Json;
use serde_json::json;

use super::*;

const KEY: &str = "bh-secret-key-123456";

fn pm(name: &str, alias: Option<&str>) -> ProviderModel {
    ProviderModel::new(name, alias)
}
fn names(v: &[ProviderModel]) -> Vec<&str> {
    v.iter().map(|m| m.name.as_str()).collect()
}
fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

mod connect;
mod plan;
mod sync;

/// Поддельный CLIProxy (управляющий API) и Bothub (`/v1/models`) на одном порту.
#[derive(Clone)]
struct Fake {
    config: Arc<Mutex<Value>>,
    upstream: Arc<Mutex<(u16, Vec<String>)>>,
    patches: Arc<Mutex<usize>>,
    /// Каталог `/api/v2/model/list`: статус и тело.
    catalog: Arc<Mutex<(u16, Value)>>,
}

async fn fake(models: Vec<ProviderModel>) -> (Fake, String) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let f = Fake {
        config: Arc::new(Mutex::new(json!([{ "name": "bothub", "base-url": format!("{base}/v1"), "prefix": "bothub", "api-key-entries": [{ "api-key": KEY }], "models": models }]))),
        upstream: Arc::new(Mutex::new((200, vec![]))),
        patches: Arc::new(Mutex::new(0)),
        catalog: Arc::new(Mutex::new((404, json!({})))),
    };
    let compat_get = |State(f): State<Fake>| async move { Json(json!({ "openai-compatibility": f.config.lock().unwrap().clone() })) };
    let compat_patch = |State(f): State<Fake>, Json(b): Json<Value>| async move {
        *f.patches.lock().unwrap() += 1;
        let mut c = f.config.lock().unwrap();
        let p = c.as_array_mut().unwrap().iter_mut().find(|p| p["name"] == b["name"]).unwrap();
        for (k, v) in b["value"].as_object().unwrap() {
            p[k] = v.clone();
        }
        Json(json!({ "status": "ok" }))
    };
    let models = |State(f): State<Fake>, h: HeaderMap| async move {
        if h.get("authorization").and_then(|v| v.to_str().ok()) != Some(&format!("Bearer {KEY}")) {
            return (StatusCode::UNAUTHORIZED, Json(json!({}))).into_response();
        }
        let (status, ids) = f.upstream.lock().unwrap().clone();
        let data: Vec<Value> = ids.iter().map(|id| json!({ "id": id, "object": "model" })).collect();
        (StatusCode::from_u16(status).unwrap(), Json(json!({ "object": "list", "data": data }))).into_response()
    };
    let catalog = |State(f): State<Fake>| async move {
        let (status, v) = f.catalog.lock().unwrap().clone();
        (StatusCode::from_u16(status).unwrap(), Json(v)).into_response()
    };
    use axum::response::IntoResponse;
    let app = axum::Router::new()
        .route("/v0/management/openai-compatibility", get(compat_get).patch(compat_patch))
        .route("/v1/models", get(models))
        .route("/api/v2/model/list", get(catalog))
        .with_state(f.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (f, base)
}

fn test_ctx(dir: &Path) -> Ctx {
    Ctx {
        home: dir.to_path_buf(),
        data_dir: dir.join("data"),
        keys_file: dir.join("keys.env"),
        path_dirs: vec![],
        proc_root: dir.join("proc"),
        runner: Arc::new(super::super::core::RealRunner),
        http: reqwest::Client::new(),
        github_api: String::new(),
        download_prefix: String::new(),
        ready_timeout: Duration::from_millis(100),
        env_keys: Default::default(),
        fallback_keys: Default::default(),
        process_keys: Default::default(),
        launchd: false,
    }
}

fn provider_models(f: &Fake) -> Vec<ProviderModel> {
    serde_json::from_value(f.config.lock().unwrap()[0]["models"].clone()).unwrap()
}

fn feats(v: &[&str]) -> Vec<String> {
    strs(v)
}

fn img(name: &str) -> ProviderModel {
    ProviderModel { image: Some(true), ..pm(name, Some(name)) }
}

/// Каталог: 50 сильных моделей чата, 21 модель изображений, видео и эмбеддинг.
fn snapshot() -> (Vec<String>, Value) {
    let chat: Vec<String> = (0..50).map(|i| format!("series{}x-9", char::from(b'a' + (i % 26) as u8)) + &"y".repeat(i / 26)).collect();
    let images = strs(&[
        "gpt-image-1", "gpt-image-1.5", "gpt-image-1-mini", "gpt-image-2", "gpt-image-2.5", "gpt-image-2.6", "gemini-2.5-flash-image", "gemini-3.1-flash-image",
        "gemini-3.1-flash-image-preview", "gemini-3.1-flash-lite-image", "gemini-3-pro-image", "gemini-3-pro-image-preview", "gemini-nano-banana-2.1", "seedream-4.5",
        "seedream-5-0-flash", "seedream-5-0-pro", "seedream-5-lite", "qwen-image-3", "qwen-image-3-pro", "recraft-v3", "grok-imagine-image-2.0",
    ]);
    let other = strs(&["veo-3.1", "grok-imagine-video", "seedance-2.0", "text-embedding-4"]);
    let mut cat: Vec<Value> = chat.iter().map(|id| json!({"id": id, "features": ["TEXT_TO_TEXT", "TOOLS"]})).collect();
    cat.push(json!({"id": "gpt-image", "features": ["TEXT_TO_IMAGE"], "children": images.iter().map(|id| json!({"id": id, "features": ["TEXT_TO_IMAGE", "IMAGE_TO_IMAGE"]})).collect::<Vec<_>>()}));
    cat.extend(other.iter().map(|id| json!({"id": id, "features": if id.contains("embed") { json!(["EMBEDDING"]) } else { json!(["TEXT_TO_VIDEO"]) }})));
    let ids: Vec<String> = chat.into_iter().chain(images).chain(other).collect();
    (ids, Value::Array(cat))
}

/// Поддельный CLIProxy: управляющий API (ключ `mk`) и клиентский `/v1/models`, где модели
/// провайдеров — `<prefix>/<модель>` (без префикса — голые) с `owned_by` = имя провайдера, как
/// у настоящего, плюс модель учётки Codex `gpt-5.5`.
async fn fake_cliproxy(compat: Value) -> (Arc<Mutex<Value>>, String) {
    let (c, base, _) = fake_cliproxy_lagging(compat, Some(0)).await;
    (c, base)
}

/// Что CLIProxy держит в памяти и отдаёт на `/v1/models`: записанный через управляющий API
/// конфиг он «замечает» (hot-reload) только после `reload_after` запросов `/v1/models`;
/// `None` — не замечает никогда, помогает только перезапуск.
struct Live {
    compat: Value,
    gets: usize,
    reload_after: Option<usize>,
}

async fn fake_cliproxy_lagging(compat: Value, reload_after: Option<usize>) -> (Arc<Mutex<Value>>, String, Arc<Mutex<Live>>) {
    use axum::response::IntoResponse;
    let live = Arc::new(Mutex::new(Live { compat: compat.clone(), gets: 0, reload_after }));
    let live2 = live.clone();
    fn authed(h: &HeaderMap) -> bool {
        h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer mk")
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(compat));
    let get_compat = |State(c): State<Arc<Mutex<Value>>>, h: HeaderMap| async move {
        if !authed(&h) {
            return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid management key" }))).into_response();
        }
        Json(json!({ "openai-compatibility": c.lock().unwrap().clone() })).into_response()
    };
    let put_compat = |State(c): State<Arc<Mutex<Value>>>, h: HeaderMap, Json(b): Json<Value>| async move {
        if !authed(&h) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        *c.lock().unwrap() = b;
        Json(json!({ "status": "ok" })).into_response()
    };
    let patch_compat = |State(c): State<Arc<Mutex<Value>>>, h: HeaderMap, Json(b): Json<Value>| async move {
        if !authed(&h) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let mut c = c.lock().unwrap();
        let p = c.as_array_mut().unwrap().iter_mut().find(|p| p["name"] == b["name"]).unwrap();
        for (k, v) in b["value"].as_object().unwrap() {
            p[k] = v.clone();
        }
        Json(json!({ "status": "ok" })).into_response()
    };
    let models = move |State(c): State<Arc<Mutex<Value>>>| {
        let live = live2.clone();
        async move {
        let snapshot = {
            let mut l = live.lock().unwrap();
            l.gets += 1;
            if l.reload_after.is_some_and(|n| l.gets > n) {
                l.compat = c.lock().unwrap().clone();
            }
            l.compat.clone()
        };
        let mut data = vec![json!({ "id": "gpt-5.5", "object": "model", "owned_by": "openai" })];
        for p in snapshot.as_array().unwrap() {
            let prefix = p["prefix"].as_str().unwrap_or("").trim().to_string();
            for m in p["models"].as_array().into_iter().flatten() {
                let id = m["alias"].as_str().or(m["name"].as_str()).unwrap();
                let id = if prefix.is_empty() { id.to_string() } else { format!("{prefix}/{id}") };
                data.push(json!({ "id": id, "object": "model", "owned_by": p["name"] }));
            }
        }
        Json(json!({ "object": "list", "data": data }))
        }
    };
    let app = axum::Router::new()
        .route("/v0/management/openai-compatibility", get(get_compat).put(put_compat).patch(patch_compat))
        .route("/v1/models", get(models))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (state, base, live)
}

/// Панель целиком на подделках: шлюз BotHub, CLIProxy с задержкой hot-reload, свой `config.yaml`
/// (порт подделки) — без настоящего CLIProxy владельца (`/proc`, окружение процесса).
async fn connect_panel(reload_after: Option<usize>) -> (tempfile::TempDir, Arc<crate::desk::Desk>, Ctx, Arc<Mutex<Value>>, Arc<Mutex<Live>>, String) {
    let dir = tempfile::tempdir().unwrap();
    let (bh, bh_base) = fake(vec![]).await;
    *bh.upstream.lock().unwrap() = (200, bothub_ids());
    let (cpx, cpx_base, live) = fake_cliproxy_lagging(json!([]), reload_after).await;
    let port: u16 = cpx_base.rsplit(':').next().unwrap().parse().unwrap();
    std::fs::create_dir_all(dir.path().join(".cli-proxy-api")).unwrap();
    std::fs::write(dir.path().join(".cli-proxy-api/config.yaml"), format!("port: {port}\n")).unwrap();
    let desk = crate::models::tests::test_desk(dir.path(), &cpx_base);
    let mut ctx = Ctx::from_desk(&desk);
    ctx.process_keys.clear();
    ctx.path_dirs.clear();
    ctx.proc_root = dir.path().join("proc");
    std::fs::create_dir_all(&ctx.proc_root).unwrap();
    ctx.fallback_keys.insert(super::super::core::MANAGEMENT_KEY.into(), "mk".into());
    (dir, desk, ctx, cpx, live, format!("{bh_base}/v1"))
}

fn got_models_changed(rx: &mut tokio::sync::broadcast::Receiver<crate::types::DeskEvent>) -> bool {
    std::iter::from_fn(|| rx.try_recv().ok()).any(|e| e == crate::types::DeskEvent::ModelsChanged)
}

fn bothub_ids() -> Vec<String> {
    strs(&["gpt-5.5", "claude-sonnet-5.5", "deepseek-v4", "grok-4.7", "qwen3.8-max", "glm-5.2"])
}

fn running(base: &str) -> super::super::detect::Detected {
    super::super::detect::Detected { reachable: true, base_url: base.into(), binary: Some(PathBuf::from("cli-proxy-api.exe")), port: 8317, ..Default::default() }
}

fn no_catalog() -> Inputs {
    Inputs { catalog_url: None, relay_upstream: "http://unused".into(), env_key: None, pinned: vec![] }
}

/// Список выбора модели панели из ответа CLIProxy (как `Models::get`).
async fn panel_list(cpx: &str) -> Vec<crate::models::ModelEntry> {
    let v: Value = reqwest::get(format!("{cpx}/v1/models")).await.unwrap().json().await.unwrap();
    crate::models::merge(&crate::models::parse_models(&v), &[], &[])
}

fn by_suffix<'a>(list: &'a [crate::models::ModelEntry], tail: &str) -> Vec<(&'a str, &'a str)> {
    list.iter().filter(|m| m.id.ends_with(tail)).map(|m| (m.id.as_str(), m.provider.as_str())).collect()
}
