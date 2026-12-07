//! MCP web: выбор провайдера, разбор выдачи, robots.txt, страница → markdown и весь путь
//! JSON-RPC через подставной сервер на 127.0.0.1 (настоящей сети в тестах нет).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::*;
use crate::config::tests::fake_env;

fn keys(list: &[(&str, &str)]) -> Keys {
    Keys(list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

fn cfg(provider: &str) -> WebConfig {
    WebConfig::from_config(&json!({ "search": { "provider": provider } }))
}

#[test]
fn config_defaults() {
    let c = WebConfig::default();
    assert!(c.enabled && c.disable_builtin_search_for_non_anthropic && c.respect_robots);
    assert_eq!((c.provider.as_str(), c.max_chars, c.searxng_url), ("auto", 20_000, None));
    let c = WebConfig::from_config(&json!({ "enabled": false, "disableBuiltinSearchForNonAnthropic": false, "search": { "provider": " Brave ", "searxngUrl": "http://s/" }, "fetch": { "respectRobots": false, "maxChars": 5 } }));
    assert!(!c.enabled && !c.disable_builtin_search_for_non_anthropic && !c.respect_robots);
    assert_eq!((c.provider.as_str(), c.max_chars, c.searxng_url.as_deref()), ("brave", 1000, Some("http://s")));
}

#[test]
fn provider_selection() {
    let env = Path::new("/d/web-mcp.env");
    let none = keys(&[]);
    assert_eq!(choose(&cfg("auto"), &none, env), Choice { provider: Some(Provider::Duckduckgo), note: None });
    assert_eq!(choose(&cfg("auto"), &keys(&[("EXA_API_KEY", "e"), ("TAVILY_API_KEY", "t")]), env).provider, Some(Provider::Tavily));
    assert_eq!(choose(&cfg("auto"), &keys(&[("BRAVE_API_KEY", "b"), ("TAVILY_API_KEY", "t")]), env).provider, Some(Provider::Brave));
    assert_eq!(choose(&cfg("auto"), &keys(&[("SEARXNG_URL", "http://s")]), env).provider, Some(Provider::Searxng));
    assert_eq!(choose(&cfg("exa"), &keys(&[("BRAVE_API_KEY", "b"), ("EXA_API_KEY", "e")]), env), Choice { provider: Some(Provider::Exa), note: None });
    assert_eq!(choose(&cfg("duckduckgo"), &keys(&[("BRAVE_API_KEY", "b")]), env).provider, Some(Provider::Duckduckgo));
    // Ключа нет — запасной выбор и пометка, чего не хватает.
    let c = choose(&cfg("brave"), &none, env);
    assert_eq!(c.provider, Some(Provider::Duckduckgo));
    assert!(c.note.unwrap().contains("нет BRAVE_API_KEY в /d/web-mcp.env"));
    let c = choose(&cfg("brave"), &keys(&[("TAVILY_API_KEY", "t")]), env);
    assert_eq!(c.provider, Some(Provider::Tavily));
    // Пустой ключ — не ключ.
    assert_eq!(choose(&cfg("auto"), &keys(&[("BRAVE_API_KEY", "")]), env).provider, Some(Provider::Duckduckgo));
    assert_eq!(choose(&cfg("off"), &none, env).provider, None);
    assert!(choose(&cfg("google"), &none, env).note.unwrap().contains("google"));
}

#[test]
fn env_file_parsing() {
    let m = parse_env("# c\nBRAVE_API_KEY='abc'\nexport TAVILY_API_KEY=\"t v\"\nEXA_API_KEY=\n");
    assert_eq!(m["BRAVE_API_KEY"], "abc");
    assert_eq!(m["TAVILY_API_KEY"], "t v");
    assert_eq!(m["EXA_API_KEY"], "");
}

const DDG_HTML: &str = r#"<html><body>
<div class="result results_links result--ad"><a class="result__a" href="https://duckduckgo.com/y.js?ad=1">Реклама</a></div>
<div class="result results_links results_links_deep web-result">
  <h2 class="result__title"><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdocs.rs%2Faxum%2F&amp;rut=abc">axum - <b>Rust</b></a></h2>
  <a class="result__snippet" href="//duckduckgo.com/l/?uddg=x">Ergonomic and modular   web framework</a>
</div>
<div class="result results_links web-result">
  <a class="result__a" href="https://github.com/tokio-rs/axum">tokio-rs/axum</a>
  <a class="result__snippet">Repo</a>
</div>
</body></html>"#;

const DDG_LITE: &str = r#"<table>
<tr><td><a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Fa" class="result-link">Example A</a></td></tr>
<tr><td class="result-snippet">First  snippet</td></tr>
<tr><td><a rel="nofollow" href="https://example.org/b" class="result-link">Example B</a></td></tr>
<tr><td class="result-snippet">Second</td></tr>
</table>"#;

#[test]
fn ddg_parsing() {
    let hits = parse_ddg_html(DDG_HTML);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0], Hit { title: "axum - Rust".into(), url: "https://docs.rs/axum/".into(), snippet: "Ergonomic and modular web framework".into(), date: None });
    assert_eq!(hits[1].url, "https://github.com/tokio-rs/axum");
    let lite = parse_ddg_lite(DDG_LITE);
    assert_eq!(lite.iter().map(|h| (h.url.as_str(), h.snippet.as_str())).collect::<Vec<_>>(), vec![("https://example.org/a", "First snippet"), ("https://example.org/b", "Second")]);
    assert!(ddg_blocked("<div class=\"anomaly-modal__title\">Unfortunately, bots use DuckDuckGo too.</div>"));
    assert!(!ddg_blocked(DDG_HTML));
}

#[test]
fn api_parsing() {
    let b = parse_brave(&json!({ "web": { "results": [{ "title": "T", "url": "https://a", "description": "x <strong>y</strong> &amp; z", "age": "2 days ago" }] } }));
    assert_eq!(b, vec![Hit { title: "T".into(), url: "https://a".into(), snippet: "x y & z".into(), date: Some("2 days ago".into()) }]);
    let t = parse_tavily(&json!({ "results": [{ "title": "T", "url": "https://b", "content": "c", "published_date": "2026-01-01" }] }));
    assert_eq!(t[0].date.as_deref(), Some("2026-01-01"));
    let e = parse_exa(&json!({ "results": [{ "title": "E", "url": "https://c", "highlights": ["h1", "h2"], "publishedDate": "2026" }, { "title": "F", "url": "https://d", "text": "txt" }] }));
    assert_eq!((e[0].snippet.as_str(), e[1].snippet.as_str()), ("h1", "txt"));
    let s = parse_searxng(&json!({ "results": [{ "title": "S", "url": "https://e", "content": "sc" }] }));
    assert_eq!(s[0].snippet, "sc");
}

#[test]
fn robots_rules() {
    let r = "User-agent: *\nDisallow: /private\nAllow: /private/open\nDisallow: /*.pdf$\n\nUser-agent: GPTBot\nDisallow: /\n";
    assert!(robots_allows(r, "/"));
    assert!(!robots_allows(r, "/private/x"));
    assert!(robots_allows(r, "/private/open/y"));
    assert!(!robots_allows(r, "/a/b.pdf"));
    assert!(robots_allows(r, "/a/b.pdf?x"));
    // Своя группа главнее `*`.
    assert!(!robots_allows("User-agent: *\nAllow: /\nUser-agent: slvs\nDisallow: /\n", "/x"));
    assert!(robots_allows("User-agent: *\nDisallow:\n", "/x"));
    assert!(robots_allows("", "/x"));
}

#[test]
fn markdown_and_window() {
    let html = format!(
        "<html><head><title> Заголовок  страницы </title><script>var x=1</script></head><body><nav><a href='/'>Меню</a></nav><main><h1>Статья</h1><p>Абзац с <a href='https://x.y'>ссылкой</a>.</p><ul><li>один</li><li>два</li></ul><p>{}</p></main><footer>Подвал</footer></body></html>",
        "текст ".repeat(50)
    );
    let (title, md) = html_to_markdown(&html);
    assert_eq!(title, "Заголовок страницы");
    assert!(md.contains("# Статья") && md.contains("[ссылкой](https://x.y)") && md.contains("- один"), "{md}");
    assert!(!md.contains("Меню") && !md.contains("Подвал") && !md.contains("var x"), "{md}");
    let w = window("абвгдеж", 2, 3);
    assert!(w.starts_with("вгд\n\n[Обрезано: показаны символы 2–5 из 7. Дальше: fetch_url с start_index=5]"), "{w}");
    assert_eq!(window("абв", 0, 10), "абв");
    assert!(window("абв", 9, 10).contains("за концом"));
}

#[tokio::test]
async fn internal_addresses_refused() {
    for u in ["http://127.0.0.1:5000/api", "http://localhost/", "http://[::1]/", "http://10.0.0.1/", "http://100.100.1.1/", "http://192.168.1.1/", "file:///etc/passwd", "http://host.ts.net/"] {
        assert!(check_public(&url::Url::parse(u).unwrap()).await.is_err(), "{u}");
    }
    assert!(check_public(&url::Url::parse("http://8.8.8.8/").unwrap()).await.is_ok());
}

// ---------- подставной интернет ----------

#[derive(Default)]
struct Seen {
    brave_token: Option<String>,
    brave_freshness: Option<String>,
    tavily_auth: Option<String>,
    exa_key: Option<String>,
}

async fn fake_upstream(brave_status: u16) -> (String, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let page = format!("<html><head><title>Example Domain</title></head><body><main><h1>Example Domain</h1><p>{}</p><p><a href=\"https://iana.org\">More</a></p></main></body></html>", "This domain is for examples. ".repeat(20));
    let app = Router::new()
        .route(
            "/brave",
            get(move |State(s): State<Arc<Mutex<Seen>>>, h: HeaderMap, Query(q): Query<HashMap<String, String>>| async move {
                let mut g = s.lock().unwrap();
                g.brave_token = h.get("x-subscription-token").map(|v| v.to_str().unwrap().to_string());
                g.brave_freshness = q.get("freshness").cloned();
                if brave_status != 200 {
                    return (axum::http::StatusCode::from_u16(brave_status).unwrap(), "quota").into_response();
                }
                Json(json!({ "web": { "results": [{ "title": format!("Brave {}", q["q"]), "url": "https://brave.example/1", "description": "d" }] } })).into_response()
            }),
        )
        .route(
            "/tavily",
            post(|State(s): State<Arc<Mutex<Seen>>>, h: HeaderMap, Json(b): Json<Value>| async move {
                s.lock().unwrap().tavily_auth = h.get("authorization").map(|v| v.to_str().unwrap().to_string());
                Json(json!({ "results": (0..b["max_results"].as_u64().unwrap()).map(|i| json!({ "title": format!("T{i}"), "url": format!("https://t/{i}"), "content": "c" })).collect::<Vec<_>>() }))
            }),
        )
        .route(
            "/exa",
            post(|State(s): State<Arc<Mutex<Seen>>>, h: HeaderMap| async move {
                s.lock().unwrap().exa_key = h.get("x-api-key").map(|v| v.to_str().unwrap().to_string());
                Json(json!({ "results": [{ "title": "E", "url": "https://e/1", "highlights": ["hl"] }] }))
            }),
        )
        .route("/searx/search", get(|Query(q): Query<HashMap<String, String>>| async move { Json(json!({ "results": [{ "title": format!("S {}", q["format"]), "url": "https://s/1", "content": "sc" }] })) }))
        .route("/ddg", post(|| async { axum::response::Html(DDG_HTML) }))
        .route("/ddg-blocked", post(|| async { axum::response::Html("<div class='anomaly-modal'>bots use DuckDuckGo too</div>") }).get(|| async { axum::response::Html("<div class='anomaly-modal'></div>") }))
        .route("/lite", get(|| async { axum::response::Html(DDG_LITE) }))
        .route("/page", get(move || { let p = page.clone(); async move { axum::response::Html(p) } }))
        .route("/moved", get(|| async { axum::response::Redirect::temporary("/page") }))
        .route("/plain", get(|| async { ([("content-type", "text/plain; charset=utf-8")], "0123456789".repeat(50)) }))
        .route("/bin", get(|| async { ([("content-type", "application/pdf")], vec![0u8; 10]) }))
        .route("/secret/x", get(|| async { "secret" }))
        .route("/robots.txt", get(|| async { "User-agent: *\nDisallow: /secret\n" }))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

fn web_with(base: &str, dir: &Path, provider: &str, env_text: Option<&str>) -> WebMcp {
    let mut w = WebMcp::new(cfg(provider), dir, &fake_env(dir));
    if let Some(t) = env_text {
        std::fs::write(w.env_file(), t).unwrap();
    }
    w.upstreams = Upstreams {
        ddg_html: format!("{base}/ddg"),
        ddg_lite: format!("{base}/lite"),
        brave: format!("{base}/brave"),
        tavily: format!("{base}/tavily"),
        exa: format!("{base}/exa"),
    };
    w.allow_private = true;
    w
}

async fn call(w: &WebMcp, tool: &str, args: Value) -> (String, bool) {
    let r = w.handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } })).await.unwrap();
    (r["result"]["content"][0]["text"].as_str().unwrap().to_string(), r["result"]["isError"].as_bool().unwrap())
}

#[tokio::test]
async fn search_through_providers() {
    let (base, seen) = fake_upstream(200).await;
    let tmp = tempfile::tempdir().unwrap();

    // Без ключей — DuckDuckGo.
    let w = web_with(&base, tmp.path(), "auto", None);
    let (t, err) = call(&w, "web_search", json!({ "query": "rust axum" })).await;
    assert!(!err && t.starts_with("Поиск «rust axum» — 2 результата (DuckDuckGo)"), "{t}");
    assert!(t.contains("https://docs.rs/axum/"));

    // Brave с ключом из env-файла, свежесть и count строкой.
    let w = web_with(&base, tmp.path(), "auto", Some("BRAVE_API_KEY=bk\n"));
    let (t, err) = call(&w, "web_search", json!({ "query": "q", "count": "3", "freshness": "week" })).await;
    assert!(!err && t.contains("(Brave Search)") && t.contains("Brave q"), "{t}");
    assert_eq!(seen.lock().unwrap().brave_token.as_deref(), Some("bk"));
    assert_eq!(seen.lock().unwrap().brave_freshness.as_deref(), Some("pw"));

    let w = web_with(&base, tmp.path(), "tavily", Some("TAVILY_API_KEY=tk\n"));
    let (t, _) = call(&w, "web_search", json!({ "query": "q", "count": 4 })).await;
    assert!(t.contains("— 4 результата (Tavily)"), "{t}");
    assert_eq!(seen.lock().unwrap().tavily_auth.as_deref(), Some("Bearer tk"));

    let w = web_with(&base, tmp.path(), "exa", Some("EXA_API_KEY=ek\n"));
    let (t, _) = call(&w, "web_search", json!({ "query": "q" })).await;
    assert!(t.contains("(Exa)") && t.contains("hl"), "{t}");
    assert_eq!(seen.lock().unwrap().exa_key.as_deref(), Some("ek"));

    let w = web_with(&base, tmp.path(), "searxng", Some(&format!("SEARXNG_URL={base}/searx/\n")));
    let (t, _) = call(&w, "web_search", json!({ "query": "q" })).await;
    assert!(t.contains("(SearXNG)") && t.contains("S json"), "{t}");

    // Провайдер из конфига без ключа — DuckDuckGo и пометка.
    let w = web_with(&base, tmp.path(), "brave", Some("BRAVE_API_KEY=\n"));
    let (t, err) = call(&w, "web_search", json!({ "query": "q" })).await;
    assert!(!err && t.contains("(DuckDuckGo)") && t.contains("нет BRAVE_API_KEY"), "{t}");
    assert_eq!(w.status().last.unwrap().provider, Some(Provider::Duckduckgo));
}

#[tokio::test]
async fn keyed_failure_falls_back_and_blocked_ddg_reports() {
    let (base, _) = fake_upstream(429).await;
    let tmp = tempfile::tempdir().unwrap();
    let w = web_with(&base, tmp.path(), "auto", Some("BRAVE_API_KEY=bk\n"));
    let (t, err) = call(&w, "web_search", json!({ "query": "q" })).await;
    assert!(!err && t.contains("(DuckDuckGo)") && t.contains("Brave Search не ответил") && t.contains("квота"), "{t}");

    // DuckDuckGo просит капчу и там, и там — ошибка с подсказкой про ключ.
    let mut w = web_with(&base, tmp.path(), "auto", Some(""));
    w.upstreams.ddg_html = format!("{base}/ddg-blocked");
    w.upstreams.ddg_lite = format!("{base}/ddg-blocked");
    let (t, err) = call(&w, "web_search", json!({ "query": "q" })).await;
    assert!(err && t.contains("проверка на робота") && t.contains("BRAVE_API_KEY"), "{t}");
    let st = w.status();
    assert!(!st.last.as_ref().unwrap().ok && st.provider == Some(Provider::Duckduckgo) && !st.keyed);

    // html пуст — запасной lite.
    let mut w = web_with(&base, tmp.path(), "auto", Some(""));
    w.upstreams.ddg_html = format!("{base}/ddg-blocked");
    let (t, err) = call(&w, "web_search", json!({ "query": "q" })).await;
    assert!(!err && t.contains("https://example.org/a"), "{t}");
}

#[tokio::test]
async fn fetch_pages() {
    let (base, _) = fake_upstream(200).await;
    let tmp = tempfile::tempdir().unwrap();
    let w = web_with(&base, tmp.path(), "auto", None);
    let (t, err) = call(&w, "fetch_url", json!({ "url": format!("{base}/moved") })).await;
    assert!(!err && t.starts_with("# Example Domain\nURL: ") && t.contains("/page\n") && t.contains("[More](https://iana.org)"), "{t}");
    let (t, _) = call(&w, "fetch_url", json!({ "url": format!("{base}/plain"), "max_chars": 100, "start_index": 10 })).await;
    assert!(t.contains("start_index=110") && t.contains("показаны символы 10–110 из 500"), "{t}");
    let (t, err) = call(&w, "fetch_url", json!({ "url": format!("{base}/bin") })).await;
    assert!(err && t.contains("не текст"), "{t}");
    let (t, err) = call(&w, "fetch_url", json!({ "url": format!("{base}/secret/x") })).await;
    assert!(err && t.contains("robots.txt"), "{t}");
    let (t, err) = call(&w, "fetch_url", json!({ "url": format!("{base}/nope") })).await;
    assert!(err && t.contains("404"), "{t}");
    let (t, err) = call(&w, "fetch_url", json!({ "url": format!("{base}/page"), "raw": true })).await;
    assert!(!err && t.contains("<main>"), "{t}");
    // Без allow_private локальный адрес не открывается.
    let mut w2 = web_with(&base, tmp.path(), "auto", None);
    w2.allow_private = false;
    let (t, err) = call(&w2, "fetch_url", json!({ "url": format!("{base}/page") })).await;
    assert!(err && t.contains("Локальные"), "{t}");
}

#[tokio::test]
async fn jsonrpc_route_and_token() {
    let tmp = tempfile::tempdir().unwrap();
    let w = WebMcp::new(WebConfig::default(), tmp.path(), &fake_env(tmp.path()));
    let path = w.write_config("http://127.0.0.1:4100").unwrap();
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(file["mcpServers"]["web"]["url"], "http://127.0.0.1:4100/mcp/web");
    // Токен переживает перезапуск панели (живые сессии продолжают работать).
    let again = WebMcp::new(WebConfig::default(), tmp.path(), &fake_env(tmp.path()));
    assert_eq!(again.token(), w.token());

    let mut h = HeaderMap::new();
    let list = br#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#;
    assert_eq!(serve(&w, false, &h, list).await.status(), 401);
    h.insert("authorization", format!("Bearer {}", w.token()).parse().unwrap());
    assert_eq!(serve(&w, true, &h, list).await.status(), 403);
    let r = serve(&w, false, &h, list).await;
    assert_eq!(r.status(), 200);
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
    let names: Vec<&str> = body["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["web_search", "fetch_url"]);
    let init = serve(&w, false, &h, br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#).await;
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(init.into_body(), 1 << 20).await.unwrap()).unwrap();
    assert_eq!(body["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(serve(&w, false, &h, br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await.status(), 202);
}

#[test]
fn status_never_shows_key_values() {
    let tmp = tempfile::tempdir().unwrap();
    let w = WebMcp::new(WebConfig::default(), tmp.path(), &fake_env(tmp.path()));
    let st = w.status();
    assert!(std::fs::read_to_string(w.env_file()).unwrap().contains("BRAVE_API_KEY="));
    assert_eq!((st.provider, st.keyed), (Some(Provider::Duckduckgo), false));
    std::fs::write(w.env_file(), "BRAVE_API_KEY=super-secret\n").unwrap();
    // Шаблон не перезаписывается.
    w.ensure_template();
    let st = w.status();
    assert_eq!((st.provider, st.keyed, st.keys["brave"], st.keys["exa"]), (Some(Provider::Brave), true, true, false));
    assert!(!serde_json::to_string(&st).unwrap().contains("super-secret"));
}

/// Живая проверка с настоящей сетью: `cargo test -p desk-server web_mcp::tests::live -- --ignored --nocapture`
/// (ключи — из `WEB_MCP_LIVE_ENV`, путь к env-файлу; без него — DuckDuckGo).
#[tokio::test]
#[ignore]
async fn live() {
    let tmp = tempfile::tempdir().unwrap();
    let w = WebMcp::new(WebConfig::default(), tmp.path(), &fake_env(tmp.path()));
    if let Ok(p) = std::env::var("WEB_MCP_LIVE_ENV") {
        std::fs::copy(p, w.env_file()).unwrap();
    }
    let (t, err) = call(&w, "fetch_url", json!({ "url": "https://example.com", "max_chars": 600 })).await;
    println!("fetch_url example.com (error={err}):\n{t}\n");
    let (t, err) = call(&w, "web_search", json!({ "query": "rust axum web framework", "count": 5 })).await;
    println!("web_search (error={err}):\n{t}");
}
