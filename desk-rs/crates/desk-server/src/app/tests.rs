//! Тесты сборки роутера и Claude-сессий: настройка сессий, модели через CLIProxy, паника → 500.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::Query;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::sessions::context_if_changed;
use super::*;
use crate::projects::MAIN_PROJECT;

#[test]
fn task_state_attached_only_when_changed() {
    let t = |s: &str| s.to_string();
    assert_eq!(context_if_changed("ctx-test-a", t("ветки: 1")).as_deref(), Some("ветки: 1"), "первое сообщение — с состоянием");
    assert_eq!(context_if_changed("ctx-test-a", t("ветки: 1")), None, "не изменилось — не повторяем");
    assert_eq!(context_if_changed("ctx-test-a", t("ветки: 2")).as_deref(), Some("ветки: 2"), "изменилось — прикладываем");
    assert_eq!(context_if_changed("ctx-test-b", t("ветки: 2")).as_deref(), Some("ветки: 2"), "другой разговор — свой учёт");
}

#[test]
fn prod_mcp_only_for_projects_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let claude_json = json!({ "mcpServers": { "clickhouse": { "command": "uvx", "args": ["mcp-clickhouse"], "env": { "CLICKHOUSE_PASSWORD": "s3cret" } } } });
    std::fs::write(tmp.path().join(".claude.json"), claude_json.to_string()).unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let config = json!({ "projects": [{ "id": "gearsmiths", "name": "Gearsmiths", "claude": { "cwd": tmp.path().join("m") } }] });
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(env));
    let mut other = session_setup(&desk, "gearsmiths").unwrap();
    // MCP `slvs` (show_image, share_file) — у всех чатов, проверяется в `board::tests`.
    let chat_mcp = |s: &mut crate::claude_api::SessionSetup| s.mcp_configs.retain(|f| !f.ends_with("-chat.json"));
    chat_mcp(&mut other);
    let web = tmp.path().join("data/mcp/web.json").to_string_lossy().into_owned();
    assert!(other.mcp_configs == vec![web.clone()] && !other.allowed_tools.iter().any(|t| t.starts_with("mcp__clickhouse")));
    let mut b = session_setup(&desk, MAIN_PROJECT).unwrap();
    chat_mcp(&mut b);
    assert_eq!(b.mcp_configs, vec![tmp.path().join(format!("data/mcp/{}.json", crate::prod_mcp::prefix_of(MAIN_PROJECT))).to_string_lossy().into_owned(), web.clone()]);
    assert!(b.allowed_tools.contains(&"mcp__clickhouse__run_query".to_string()));
    assert!(!serde_json::to_string(&b).unwrap().contains("s3cret"));
    // Решает настройка `prodMcp`, а не id: рабочий проект с ней получает те же серверы,
    // Bothub без неё — нет.
    let config = json!({ "projects": [{ "id": MAIN_PROJECT, "prodMcp": false }, { "id": "gearsmiths", "name": "Gearsmiths", "prodMcp": true, "claude": { "cwd": tmp.path().join("m") } }] });
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &crate::config::tests::fake_env(tmp.path()), tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(crate::config::tests::fake_env(tmp.path())));
    let mut m = session_setup(&desk, "gearsmiths").unwrap();
    chat_mcp(&mut m);
    // Свои файлы у каждого проекта: у Gearsmiths — `mcp/gearsmiths-prod.json`.
    assert_eq!(m.mcp_configs, vec![tmp.path().join("data/mcp/gearsmiths-prod.json").to_string_lossy().into_owned(), web.clone()]);
    assert!(m.allowed_tools.contains(&"mcp__clickhouse__run_query".to_string()));
    let mut b = session_setup(&desk, MAIN_PROJECT).unwrap();
    chat_mcp(&mut b);
    assert!(b.mcp_configs == vec![web.clone()] && !b.allowed_tools.iter().any(|t| t.starts_with("mcp__clickhouse")));
}

#[test]
fn web_mcp_for_every_session() {
    let tmp = tempfile::tempdir().unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let config = json!({ "projects": [{ "id": "gearsmiths", "name": "Gearsmiths", "autonomy": "project", "claude": { "cwd": tmp.path().join("m") } }] });
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(env));
    let web = tmp.path().join("data/mcp/web.json");
    for pid in ["gearsmiths", MAIN_PROJECT] {
        let s = session_setup(&desk, pid).unwrap();
        assert!(s.mcp_configs.contains(&web.to_string_lossy().into_owned()), "{pid}");
        for t in crate::web_mcp::TOOLS {
            assert_eq!(s.allowed_tools.iter().filter(|a| *a == t).count(), 1, "{pid} {t}");
        }
        assert_eq!(s.non_claude_disallowed_tools, vec!["WebSearch"]);
        assert!(s.append.contains("mcp__web__web_search"));
    }
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&web).unwrap()).unwrap();
    assert_eq!(file["mcpServers"]["web"]["url"], format!("http://127.0.0.1:{}/mcp/web", desk.config().port));
    assert_eq!(file["mcpServers"]["web"]["headers"]["Authorization"], format!("Bearer {}", desk.web_mcp.token()));
    assert!(tmp.path().join("data/web-mcp.env").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&web).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(tmp.path().join("data/web-mcp.env")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // Выключено в конфиге — сессии без MCP web.
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[json!({ "web": { "enabled": false } })]), &crate::config::tests::fake_env(tmp.path()), tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data2"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(crate::config::tests::fake_env(tmp.path())));
    let mut s = session_setup(&desk, MAIN_PROJECT).unwrap();
    s.mcp_configs.retain(|f| !f.ends_with("-chat.json"));
    assert!(s.mcp_configs.is_empty() && s.non_claude_disallowed_tools.is_empty() && !s.allowed_tools.iter().any(|t| t.starts_with("mcp__web")));
}

#[test]
fn parse_ids() {
    assert_eq!(parse_id("12").unwrap(), 12);
    assert!(parse_id("0").is_err() && parse_id("x").is_err() && parse_id("1.5").is_err());
}

/// Поддельный CLIProxy: `/v1/models` (OpenAI-форма) и управляющий API с двумя учётками.
async fn fake_proxy(hits: Arc<std::sync::atomic::AtomicUsize>) -> String {
    let auth = |h: &HeaderMap, key: &str| h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {key}"));
    let app = Router::new()
        .route(
            "/v1/models",
            get(move |h: HeaderMap| {
                let hits = hits.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    if !auth(&h, "client") {
                        return (StatusCode::UNAUTHORIZED, Json(json!({}))).into_response();
                    }
                    Json(json!({"object": "list", "data": [
                        {"id": "claude-sonnet-4-5", "object": "model", "owned_by": "anthropic"},
                        {"id": "gpt-5", "object": "model", "owned_by": "openai"},
                        {"id": "gemini-2.5-pro", "object": "model", "owned_by": "google"},
                        {"id": "cursor/gpt-5.4-mini-none", "object": "model", "owned_by": "cursor"}
                    ]}))
                    .into_response()
                }
            }),
        )
        .route(
            "/v0/management/auth-files",
            get(move |h: HeaderMap| async move {
                if !auth(&h, "mgmt") {
                    return (StatusCode::UNAUTHORIZED, Json(json!({}))).into_response();
                }
                Json(json!({"files": [
                    {"id": "c.json", "name": "c.json", "provider": "codex", "email": "me@codex", "disabled": false, "status": "active"},
                    {"id": "g.json", "name": "g.json", "provider": "gemini-cli", "email": "me@gem", "unavailable": true}
                ]}))
                .into_response()
            }),
        )
        .route(
            "/v0/management/auth-files/models",
            get(|Query(q): Query<HashMap<String, String>>| async move {
                Json(match q.get("name").map(String::as_str) {
                    Some("c.json") => json!({"models": [{"id": "gpt-5", "display_name": "GPT-5", "owned_by": "openai"}]}),
                    Some("g.json") => json!({"models": [{"id": "gemini-2.5-pro", "owned_by": "google"}]}),
                    _ => json!({"models": []}),
                })
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn serve_desk(vars: &[(&str, &str)], config: Value) -> (String, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let mut env = crate::config::tests::fake_env(tmp.path());
    env.vars.insert("CLIPROXY_KEYS".into(), tmp.path().join("none.env").to_string_lossy().into_owned());
    for (k, v) in vars {
        env.vars.insert((*k).into(), (*v).into());
    }
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[config]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(env));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(desk)).await.unwrap() });
    (format!("http://{addr}"), tmp)
}

#[tokio::test]
async fn models_route_lists_proxy_models_with_accounts() {
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let proxy = fake_proxy(hits.clone()).await;
    let (base, _tmp) = serve_desk(
        &[("CLIPROXY_BASE_URL", &proxy), ("CLIPROXY_CLIENT_KEY", "client"), ("CLIPROXY_MANAGEMENT_KEY", "mgmt")],
        json!({
            "claude": {"model": "sonnet", "models": [{"id": "qwen3-coder-plus", "label": "Qwen3 Coder"}]},
            "projects": [{"id": "mega", "claude": {"model": "gpt-5"}}]
        }),
    )
    .await;
    let get = |url: String| async move { reqwest::get(url).await.unwrap().json::<Value>().await.unwrap() };
    let v = get(format!("{base}/api/claude/models?project=mega")).await;
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["defaultModel"], "gpt-5");
    let ids: Vec<&str> = v["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["claude-sonnet-4-5", "gpt-5", "gemini-2.5-pro", "qwen3-coder-plus"]);
    let gpt = &v["models"][1];
    assert_eq!((gpt["provider"].as_str(), gpt["label"].as_str(), gpt["available"].as_bool()), (Some("openai"), Some("GPT-5"), Some(true)));
    assert_eq!(gpt["accounts"], json!(["me@codex"]));
    // Единственная учётка Gemini недоступна.
    assert_eq!(v["models"][2]["available"], false);
    assert_eq!(v["models"][3]["source"], "config");
    // Другой проект — общий default; список из кэша (60 с).
    let v = get(format!("{base}/api/claude/models")).await;
    assert_eq!(v["defaultModel"], "sonnet");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    get(format!("{base}/api/claude/models?fresh=1")).await;
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    // Мелкую быструю модель Cursor отбор прячет, `all=1` (выбор модели компаньона) — нет.
    let all = get(format!("{base}/api/claude/models?project=mega&all=1")).await;
    let ids: Vec<&str> = all["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"cursor/gpt-5.4-mini-none"), "{ids:?}");
    assert_eq!(all["defaultModel"], "gpt-5");
}

/// Паника обработчика — ответ 500 с текстом, а не оборванное соединение («Load failed»).
#[tokio::test]
async fn handler_panic_becomes_500_with_text() {
    let tmp = tempfile::tempdir().unwrap();
    let env = crate::config::tests::fake_env(tmp.path());
    let cfg = crate::config::build_config(&crate::config::merge_layers(&[json!({})]), &env, tmp.path()).unwrap();
    let paths = crate::config::Paths { desk_root: tmp.path().into(), data_dir: tmp.path().join("data"), web_dist: tmp.path().join("dist") };
    let desk = Desk::new(paths, cfg, Arc::new(env));
    async fn boom() -> &'static str {
        panic!("сломалось на кириллице")
    }
    let app = Router::new().route("/api/boom", get(boom)).layer(axum::middleware::from_fn_with_state(desk.clone(), watch_request)).with_state(desk);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let r = reqwest::get(format!("http://{addr}/api/boom")).await.expect("соединение не должно обрываться");
    assert_eq!(r.status(), 500);
    let v: Value = r.json().await.unwrap();
    assert!(v["error"].as_str().unwrap().contains("сломалось на кириллице"), "{v}");
}

#[tokio::test]
async fn models_route_falls_back_without_proxy() {
    let (base, _tmp) = serve_desk(&[("CLIPROXY_BASE_URL", "http://127.0.0.1:9"), ("CLIPROXY_CLIENT_KEY", "client")], json!({})).await;
    let v: Value = reqwest::get(format!("{base}/api/claude/models")).await.unwrap().json().await.unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("CLIProxy недоступен"), "{v}");
    let ids: Vec<&str> = v["models"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.is_empty(), "CLIProxy лежит — неработающих алиасов Claude в списке нет: {ids:?}");
    assert_eq!(v["defaultModel"], Value::Null);
}
