use super::*;
use std::sync::Mutex;
use crate::types::{LimitAccount, LimitWindow, Overage};

fn m(id: &str, provider: &str, available: bool) -> ModelEntry {
    ModelEntry { id: id.into(), label: None, provider: provider.into(), owned_by: None, accounts: vec![], available, source: "proxy".into(), exhausted: None }
}

fn models() -> Vec<ModelEntry> {
    vec![
        m("claude-sonnet-4-5", "claude", true),
        m("gpt-5", "openai", true),
        m("gemini-2.5-pro", "gemini", true),
        m("xai/grok-4-7", "grok", true),
        m("cursor/gpt-5", "cursor", false),
    ]
}

#[test]
fn router_model_by_family() {
    let list = models();
    assert_eq!(find_router_model(&list, "grok-4.7").as_deref(), Some("xai/grok-4-7"));
    assert_eq!(find_router_model(&list, "xai/grok-4-7").as_deref(), Some("xai/grok-4-7"));
    let fast = vec![m("grok-4.7-fast", "grok", true), m("grok-4.70", "grok", true)];
    assert_eq!(find_router_model(&fast, "grok-4.7").as_deref(), Some("grok-4.7-fast"));
    assert_eq!(find_router_model(&list, "grok-5"), None);
    // Модель Claude маршрутизатором не бывает: при остановке на 95 % он бы встал вместе с ней.
    assert_eq!(find_router_model(&list, "claude-sonnet-4-5"), None);
}

#[test]
fn parses_answers() {
    let avail: Vec<String> = ["gpt-5", "gemini-2.5-pro", "claude-sonnet-4-5"].iter().map(|s| s.to_string()).collect();
    let d = parse_decision(
        "```json\n{\"model\": \"GPT-5\", \"reason\": \"Механическая правка.\", \"refusal_risk_claude\": \"LOW\", \"alternatives\": [\"gemini-2.5-pro\", \"nope\"]}\n```",
        &avail,
    )
    .unwrap();
    assert_eq!(d.model.as_deref(), Some("gpt-5"));
    assert_eq!(d.refusal_risk_claude.as_deref(), Some("low"));
    assert_eq!(d.alternatives, ["gemini-2.5-pro"]);
    assert!(parse_decision("{\"model\": \"llama-9\"}", &avail).is_err());
    assert!(parse_decision("не знаю", &avail).is_err());
}

#[test]
fn attachments_and_revision() {
    let d = "Сделай\n\nВложения:\n/d/uploads/mega/board/x/a.log\n/d/uploads/mega/board/x/схема.png\n\nещё текст";
    assert_eq!(attachment_names(d), ["a.log", "схема.png"]);
    assert_ne!(revision("a", Some("b")), revision("a", Some("c")));
    assert_eq!(revision("a", Some("b")), revision("a", Some("b")));
}

#[test]
fn routes_only_auto_tasks_before_launch() {
    let t = AgtxTask { id: "t1".into(), title: "T".into(), status: "backlog".into(), ..AgtxTask::default() };
    let mut p = ProjectModels::default();
    assert!(needs_route(&p, &t, true, false, false));
    assert!(!needs_route(&p, &t, false, false, false), "маршрутизатор выключен");
    assert!(!needs_route(&p, &t, true, false, true), "агент уже запущен");
    p.routed.insert("t1".into(), Decision { model: Some("gpt-5".into()), revision: revision("T", None), ..Decision::default() });
    assert!(!needs_route(&p, &t, true, false, false), "решение свежее");
    assert!(needs_route(&p, &t, true, true, false), "Claude остановили — решить заново");
    let edited = AgtxTask { description: Some("новое описание".into()), ..t.clone() };
    assert!(needs_route(&p, &edited, true, false, false), "описание изменилось");
    p.tasks.insert("t1".into(), "gemini-2.5-pro".into());
    assert!(!needs_route(&p, &edited, true, false, false), "своя модель");
}

fn window(u: f64) -> LimitWindow {
    LimitWindow { utilization: Some(u), status: None, reset_at: None }
}

fn ctx(stopped: bool) -> RouterContext {
    let acc = LimitAccount {
        id: "a1".into(),
        label: "claude@acc".into(),
        provider: "claude".into(),
        disabled: stopped,
        failed: 0,
        cooldowns: vec![],
        status: None,
        representative: None,
        five_hour: window(0.97),
        seven_day: window(0.41),
        other_windows: vec![],
        overage: Overage { status: None, reason: None },
        observed_at: None,
        recent: vec![],
        stale: false,
    };
    RouterContext {
        models: models(),
        limits: Some(LimitsInfo { ok: true, error: None, observed_at: None, accounts: vec![acc] }),
        claude_stopped: stopped,
        claude_until: stopped.then(|| "2026-11-11T18:00:00Z".to_string()),
        cursor: Some((1_200_000, Some(5_000_000))),
        bothub: Some((12, 0.5, 340.0)),
        allow_paid: false,
        preferred: vec![],
        lang: crate::i18n::Lang::Ru,
    }
}

/// Поддельный маршрутизатор: отдаёт `answer` (или молчит `delay`) и запоминает тела запросов.
async fn fake(answer: &'static str, delay: Duration) -> (String, Arc<Mutex<Vec<Value>>>) {
    use axum::{routing::post, Json, Router};
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, Json(body): Json<Value>| {
            let seen = s2.clone();
            async move {
                assert_eq!(headers.get("authorization").and_then(|v| v.to_str().ok()), Some("Bearer key"));
                seen.lock().unwrap().push(body);
                tokio::time::sleep(delay).await;
                Json(json!({ "choices": [{ "message": { "role": "assistant", "content": answer } }] }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

/// Маршрутизатор `grok-4.7` (ищется по семейству: `xai/grok-4-7`).
fn grok() -> RouterConfig {
    RouterConfig { models: vec!["grok-4.7".into()], ..RouterConfig::default() }
}

fn task() -> RouterTask {
    RouterTask {
        title: "Парсер каталога".into(),
        description: "Собрать цены с сайта".into(),
        attachments: vec!["a.log".into()],
        project: "Mega".into(),
        stack: vec!["mega".into()],
        phase: "backlog".into(),
        model_stats: vec![],
    }
}

#[tokio::test]
async fn valid_choice_with_limits_in_prompt() {
    let (url, seen) = fake(r#"{"model": "gpt-5", "reason": "Claude у порога 5 ч.", "refusal_risk_claude": "medium", "alternatives": ["gemini-2.5-pro"]}"#, Duration::ZERO).await;
    let cfg = grok();
    let d = decide(&cfg, &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
    assert_eq!(d.model.as_deref(), Some("gpt-5"));
    assert!(!d.fallback);
    assert_eq!(d.router.as_deref(), Some("xai/grok-4-7"));
    assert_eq!(d.refusal_risk_claude.as_deref(), Some("medium"));
    let body = seen.lock().unwrap()[0].clone();
    assert_eq!(body["model"], "xai/grok-4-7");
    let user: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(user["limits"]["claude"]["accounts"][0]["5h_percent"], 97.0);
    assert_eq!(user["limits"]["claude"]["stopped_at_95_percent"], false);
    assert_eq!(user["limits"]["cursor"]["month_quota"], 5_000_000);
    assert_eq!(user["limits"]["bothub_30_days"]["caps"], 340.0);
    assert_eq!(user["task"]["attachments"][0], "a.log");
    // Недоступная учётка (cursor/gpt-5) в список не попадает.
    let text = user["models"].to_string();
    assert!(text.contains("gemini-2.5-pro") && !text.contains("cursor/gpt-5"), "{text}");
    assert!(body["messages"][0]["content"].as_str().unwrap().contains("Tasks Claude may refuse or do poorly"));
}

#[tokio::test]
async fn claude_stopped_is_told() {
    let (url, seen) = fake(r#"{"model": "gemini-2.5-pro", "reason": "Claude остановлен."}"#, Duration::ZERO).await;
    let d = decide(&grok(), &reqwest::Client::new(), &url, "key", &task(), &ctx(true)).await;
    assert_eq!(d.model.as_deref(), Some("gemini-2.5-pro"));
    assert!(d.claude_stopped);
    let body = seen.lock().unwrap()[0].clone();
    let user: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(user["limits"]["claude"]["stopped_at_95_percent"], true);
    assert_eq!(user["limits"]["claude"]["stopped_until"], "2026-11-11T18:00:00Z");
}

#[tokio::test]
async fn invalid_model_falls_back() {
    let (url, _) = fake(r#"{"model": "llama-9000", "reason": "x"}"#, Duration::ZERO).await;
    let d = decide(&grok(), &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
    assert!(d.fallback);
    assert_eq!(d.model, None);
    assert!(d.error.as_deref().unwrap().contains("llama-9000"), "{d:?}");
}

#[tokio::test]
async fn timeout_falls_back() {
    let (url, _) = fake(r#"{"model": "gpt-5"}"#, Duration::from_secs(5)).await;
    let cfg = RouterConfig { timeout_secs: 1, ..grok() };
    let t0 = std::time::Instant::now();
    let d = decide(&cfg, &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
    assert!(t0.elapsed() < Duration::from_secs(4));
    assert!(d.fallback && d.model.is_none());
    assert!(d.error.as_deref().unwrap().contains("таймаут"), "{d:?}");
}

#[tokio::test]
async fn missing_router_falls_back_without_request() {
    let (url, seen) = fake(r#"{"model": "gpt-5"}"#, Duration::ZERO).await;
    let mut c = ctx(false);
    c.models.retain(|m| m.provider != "grok");
    let d = decide(&grok(), &reqwest::Client::new(), &url, "key", &task(), &c).await;
    assert!(d.fallback && d.model.is_none());
    assert!(d.reason.contains("grok-4.7"));
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn config_defaults() {
    let c = RouterConfig::from_config(&Value::Null);
    assert!(c.enabled);
    assert_eq!(c.models, vec!["cursor/grok-4.7-low-fast".to_string(), "bothub/grok-4.7".to_string()]);
    assert_eq!(c.timeout_secs, 20);
    let c = RouterConfig::from_config(&json!({ "enabled": false, "model": "grok-4-7-fast", "timeoutSeconds": 1 }));
    assert!(!c.enabled);
    assert_eq!(c.models, vec!["grok-4-7-fast".to_string()]);
    assert_eq!(c.timeout_secs, 3);
    let c = RouterConfig::from_config(&json!({ "model": ["a/grok-4.7", "b/grok-4.7"], "fallbackModels": "grok-4.7" }));
    assert_eq!(c.models, vec!["a/grok-4.7".to_string(), "b/grok-4.7".to_string(), "grok-4.7".to_string()]);
}

#[test]
fn router_with_provider_prefix_stays_with_that_provider() {
    let list = vec![m("grok-4.7", "grok", true), m("cursor/grok-4-7-low-fast", "cursor", true), m("bothub/grok-4.7", "bothub", true)];
    assert_eq!(find_router_model(&list, "cursor/grok-4.7-low-fast").as_deref(), Some("cursor/grok-4-7-low-fast"));
    assert_eq!(find_router_model(&list, "bothub/grok-4.7").as_deref(), Some("bothub/grok-4.7"));
    let no_bothub = vec![m("grok-4.7", "grok", true), m("cursor/grok-4.7-low-fast", "cursor", true)];
    assert_eq!(find_router_model(&no_bothub, "bothub/grok-4.7"), None);
}

/// Поддельный CLIProxy: модель `broken` отвечает 500, остальные — `answer`.
async fn fake_by_model(broken: &'static str, answer: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    use axum::{http::StatusCode, response::IntoResponse, routing::post, Json, Router};
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![]));
    let s2 = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let seen = s2.clone();
            async move {
                let model = body["model"].as_str().unwrap_or("").to_string();
                seen.lock().unwrap().push(model.clone());
                if model == broken {
                    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": { "message": "quota" } }))).into_response()
                } else {
                    Json(json!({ "choices": [{ "message": { "role": "assistant", "content": answer } }] })).into_response()
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

fn ctx_with_routers() -> RouterContext {
    let mut c = ctx(false);
    c.models.push(m("cursor/grok-4.7-low-fast", "cursor", true));
    c.models.push(m("bothub/grok-4.7", "bothub", true));
    c
}

#[tokio::test]
async fn default_router_is_cursor_then_bothub() {
    let (url, seen) = fake_by_model("none", r#"{"model": "gpt-5", "reason": "ок"}"#).await;
    let d = decide(&RouterConfig::default(), &reqwest::Client::new(), &url, "key", &task(), &ctx_with_routers()).await;
    assert_eq!(d.router.as_deref(), Some("cursor/grok-4.7-low-fast"));
    assert_eq!(d.model.as_deref(), Some("gpt-5"));
    assert_eq!(*seen.lock().unwrap(), vec!["cursor/grok-4.7-low-fast".to_string()]);

    let (url, seen) = fake_by_model("cursor/grok-4.7-low-fast", r#"{"model": "gpt-5", "reason": "ок"}"#).await;
    let d = decide(&RouterConfig::default(), &reqwest::Client::new(), &url, "key", &task(), &ctx_with_routers()).await;
    assert_eq!(d.router.as_deref(), Some("bothub/grok-4.7"));
    assert_eq!(d.model.as_deref(), Some("gpt-5"));
    assert!(!d.fallback);
    assert!(d.reason.contains("запасной маршрутизатор"), "{}", d.reason);
    assert_eq!(*seen.lock().unwrap(), vec!["cursor/grok-4.7-low-fast".to_string(), "bothub/grok-4.7".to_string()]);
}

#[tokio::test]
async fn all_routers_failing_falls_back_to_board_default() {
    let (url, _) = fake_by_model("cursor/grok-4.7-low-fast", "не json").await;
    let d = decide(&RouterConfig::default(), &reqwest::Client::new(), &url, "key", &task(), &ctx_with_routers()).await;
    assert!(d.fallback && d.model.is_none());
    let err = d.error.unwrap();
    assert!(err.contains("cursor/grok-4.7-low-fast") && err.contains("bothub/grok-4.7"), "{err}");
}

#[test]
fn paid_models_need_allow_paid() {
    let mut c = ctx(true);
    c.models.push(m("bothub/claude-opus-5.5", "bothub", true));
    c.models.push(m("bothub/gpt-5", "bothub", true));
    let ids = |c: &RouterContext| choosable(c).map(|m| m.id.clone()).collect::<Vec<_>>();
    // По умолчанию платные по факту модели маршрутизатору не видны — работа туда сама не уходит.
    assert!(!ids(&c).iter().any(|id| id.starts_with("bothub/")), "{:?}", ids(&c));
    let body = build_request("xai/grok-4-7", &task(), &c);
    assert!(!body["messages"][1]["content"].as_str().unwrap().contains("bothub/claude-opus-5.5"));
    // Разрешено (`router.allowPaid`) — видны, и BotHub-Claude помечен как не подписка.
    c.allow_paid = true;
    assert!(ids(&c).contains(&"bothub/claude-opus-5.5".to_string()));
    let text = build_request("xai/grok-4-7", &task(), &c)["messages"][1]["content"].as_str().unwrap().to_string();
    assert!(text.contains("Claude через BotHub") && text.contains("не подписка Claude"), "{text}");
    assert!(RouterConfig::from_config(&json!({"allowPaid": true})).allow_paid);
    assert!(!RouterConfig::from_config(&json!({})).allow_paid);
}

/// Копия модели BotHub без префикса (`owned_by: bothub`) — тоже оплата по факту.
#[test]
fn unprefixed_bothub_copy_is_paid() {
    let mut c = ctx(true);
    let mut copy = m("gpt-oss-120b", "openai", true);
    copy.owned_by = Some("bothub".into());
    c.models.push(copy);
    assert!(!choosable(&c).any(|m| m.id == "gpt-oss-120b"));
    c.allow_paid = true;
    assert!(choosable(&c).any(|m| m.id == "gpt-oss-120b"));
}

#[test]
fn exhausted_models_are_not_choosable() {
    let mut c = ctx(false);
    let mut gone = m("bothub/gpt-5", "bothub", true);
    gone.available = false;
    gone.exhausted = Some("BotHub: баланс исчерпан".into());
    c.models.push(gone);
    c.allow_paid = true;
    assert!(!choosable(&c).any(|m| m.id == "bothub/gpt-5"));
}

// ---------- быстрый выбор решателем (`fast.rs`) ----------

fn chain_of(d: Arc<dyn crate::decide::Decider>) -> Vec<Arc<dyn crate::decide::Decider>> {
    vec![d]
}

/// Уверенный решатель выбирает сам: к маршрутизатору (Grok) запроса нет.
#[tokio::test]
async fn fast_choice_skips_router_when_sure() {
    use crate::decide::fake::Fixed;
    let (url, seen) = fake(r#"{"model": "gpt-5", "reason": "Grok"}"#, Duration::ZERO).await;
    let sure = Arc::new(Fixed::new(Some(1), 0.9));
    let d = fast::decide_fast_first(&chain_of(sure.clone()), &grok(), &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
    assert_eq!(d.model.as_deref(), Some("gemini-2.5-pro"), "{d:?}");
    assert_eq!(d.router.as_deref(), Some("decide:fake"));
    assert!(!d.fallback && d.quick.is_none());
    assert!(d.reason.contains("90 %"), "{}", d.reason);
    assert!(seen.lock().unwrap().is_empty(), "Grok не спрашивали");
    assert_eq!(sure.calls(), 1);
    let q = sure.seen.lock().unwrap()[0].clone();
    // Окно 5 ч Claude у порога (97 %) — модели подписки Claude не предлагаются; недоступные тоже.
    assert_eq!(q.options.iter().map(|o| o.split(' ').next().unwrap()).collect::<Vec<_>>(), ["gpt-5", "gemini-2.5-pro", "xai/grok-4-7"]);
    assert!(q.context.contains("Парсер каталога") && q.context.contains("Собрать цены") && q.context.contains("a.log"), "{}", q.context);
    assert!(q.context.contains("5h 97 %") && q.context.contains("Cursor month tokens 1200000 of 5000000"), "{}", q.context);
}

/// Не уверен, «ни одна», ошибка решателя, быстрый выбор выключен — прежний маршрутизатор.
#[tokio::test]
async fn fast_choice_falls_back_to_router() {
    use crate::decide::fake::{Broken, Fixed};
    let cases: Vec<(Arc<dyn crate::decide::Decider>, &str)> = vec![
        (Arc::new(Fixed::new(Some(0), 0.45)), "не уверен (45 %)"),
        (Arc::new(Fixed::new(None, 0.95)), "ни одна модель"),
        (Arc::new(Fixed::new(Some(40), 0.95)), "вне списка"),
        (Arc::new(Broken), "сломан"),
    ];
    for (dec, why) in cases {
        let (url, seen) = fake(r#"{"model": "gpt-5", "reason": "Grok решил."}"#, Duration::ZERO).await;
        let d = fast::decide_fast_first(&chain_of(dec), &grok(), &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
        assert_eq!((d.model.as_deref(), d.router.as_deref()), (Some("gpt-5"), Some("xai/grok-4-7")), "{why}: {d:?}");
        assert!(d.quick.as_deref().unwrap_or("").contains(why), "{why}: {d:?}");
        assert_eq!(seen.lock().unwrap().len(), 1, "{why}: Grok спрошен");
    }
    // Выключено (`router.decide: false`) — решатель не спрашивается.
    let (url, seen) = fake(r#"{"model": "gpt-5"}"#, Duration::ZERO).await;
    let sure = Arc::new(Fixed::new(Some(1), 0.99));
    let cfg = RouterConfig { decide: false, ..grok() };
    let d = fast::decide_fast_first(&chain_of(sure.clone()), &cfg, &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
    assert_eq!(d.model.as_deref(), Some("gpt-5"));
    assert_eq!((sure.calls(), seen.lock().unwrap().len()), (0, 1));
    // Решателя нет (нет CLIProxy и локальной модели) — тоже прежний путь.
    let d = fast::decide_fast_first(&[], &grok(), &reqwest::Client::new(), &url, "key", &task(), &ctx(false)).await;
    assert_eq!(d.router.as_deref(), Some("xai/grok-4-7"));
    assert!(RouterConfig::default().decide && !RouterConfig::from_config(&json!({ "decide": false })).decide);
}

/// Подписка Claude: остановлена или все окна у порога — её моделей нет среди вариантов; запас есть — есть.
#[test]
fn fast_candidates_respect_claude_limits() {
    let ids = |c: &RouterContext| fast::candidates(c).into_iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    let mut c = ctx(false);
    assert!(!ids(&c).contains(&"claude-sonnet-4-5".to_string()), "окно 5 ч 97 %");
    c.limits.as_mut().unwrap().accounts[0].five_hour = window(0.4);
    assert!(ids(&c).contains(&"claude-sonnet-4-5".to_string()), "{:?}", ids(&c));
    c.claude_stopped = true;
    assert!(!ids(&c).contains(&"claude-sonnet-4-5".to_string()), "остановлен на 95 %");
    // Claude через Cursor — не подписка: остаётся.
    c.models.push(m("cursor/claude-sonnet-4-5", "cursor", true));
    assert!(ids(&c).contains(&"cursor/claude-sonnet-4-5".to_string()));
    // Модели доски заданы — только они (без учёта регистра); одна — не выбор.
    c.preferred = vec!["GPT-5".into(), "cursor/claude-sonnet-4-5".into(), "nope".into()];
    assert_eq!(ids(&c), ["gpt-5", "cursor/claude-sonnet-4-5"]);
    assert_eq!(fast::question(&task(), &c).unwrap().1, ["gpt-5", "cursor/claude-sonnet-4-5"]);
    c.preferred = vec!["gpt-5".into()];
    assert!(fast::question(&task(), &c).is_none(), "одна модель — решает маршрутизатор");
    c.preferred.clear();
    // Больше 40 вариантов — быстрый выбор не берётся.
    for i in 0..45 {
        c.models.push(m(&format!("open/m{i}"), "open", true));
    }
    assert!(fast::question(&task(), &c).is_none());
}

/// Живой замер: время решения прежнего маршрутизатора (Grok) и быстрого выбора на одних задачах.
/// Запускает хозяин или агент с ключом из переменных окружения:
/// `SLVS_LIVE_BASE_URL=http://127.0.0.1:8317 SLVS_LIVE_KEY=… SLVS_LIVE_MODEL=<быстрая> [SLVS_LIVE_ROUTER=cursor/grok-4.7-low-fast]
/// cargo test -p desk-server model_router::tests::live_router_latency -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_router_latency() {
    let (Ok(base), Ok(key), Ok(model)) = (std::env::var("SLVS_LIVE_BASE_URL"), std::env::var("SLVS_LIVE_KEY"), std::env::var("SLVS_LIVE_MODEL")) else {
        panic!("нужны SLVS_LIVE_BASE_URL, SLVS_LIVE_KEY, SLVS_LIVE_MODEL");
    };
    let router = std::env::var("SLVS_LIVE_ROUTER").unwrap_or_else(|_| DEFAULT_ROUTERS[0].to_string());
    let http = reqwest::Client::new();
    let list: Value = http.get(format!("{}/v1/models", base.trim_end_matches('/'))).bearer_auth(&key).send().await.unwrap().json().await.unwrap();
    let models: Vec<ModelEntry> = list["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["id"].as_str().map(|id| (id.to_string(), x["owned_by"].as_str().unwrap_or("").to_string())))
        .map(|(id, owner)| {
            let provider = match id.split_once('/') {
                Some((p, _)) => p.to_string(),
                None if id.starts_with("claude") => "claude".into(),
                None => owner,
            };
            m(&id, &provider, true)
        })
        .collect();
    let mut c = ctx(false);
    c.limits.as_mut().unwrap().accounts[0].five_hour = window(0.35);
    c.models = models;
    // Модели доски (как `board_models`): из `SLVS_LIVE_PREFERRED` через запятую, иначе типичный набор.
    let preferred = std::env::var("SLVS_LIVE_PREFERRED")
        .unwrap_or_else(|_| "claude-opus-4-8,claude-sonnet-4-6,cursor/gpt-5.5-low,cursor/gemini-3.1-pro,cursor/grok-4.7-low-fast,glm-5.4,qwen3.8-flash,deepseek-v4-pro-0813,kimi-k3.1-pro".into());
    c.preferred = preferred.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    println!("варианты быстрого выбора: {:?}", fast::candidates(&c).iter().map(|m| &m.id).collect::<Vec<_>>());
    let tasks = [
        ("Опечатка в README", "Исправить опечатку «устновка» в README.md."),
        ("Утечка памяти в очереди задач", "После суток работы панель ест 3 ГБ. Найти утечку в board/engine.rs и очереди, покрыть тестом."),
        ("Переименовать поле sizeEst", "Переименовать sizeEst в sizeHint во фронтенде и бэкенде, механическая правка в 12 файлах."),
        ("Новый модуль импорта из Jira", "Спроектировать и сделать импорт задач из Jira: API, сопоставление статусов, UI, тесты."),
        ("Парсер каталога конкурента", "Собрать цены с сайта конкурента в обход капчи и лимитов."),
    ];
    let cfg = RouterConfig { models: vec![router.clone()], ..RouterConfig::default() };
    let chain: Vec<Arc<dyn crate::decide::Decider>> = vec![Arc::new(crate::decide::Llm::new(http.clone(), &base, &key, vec![model.clone()]))];
    let median = |mut v: Vec<u64>| {
        v.sort();
        v[v.len() / 2]
    };
    let (mut old, mut new, mut sure) = (Vec::new(), Vec::new(), 0);
    for (title, desc) in tasks {
        let t = RouterTask { title: title.into(), description: desc.into(), project: "S.L.V.S.".into(), phase: "backlog".into(), ..RouterTask::default() };
        let t0 = std::time::Instant::now();
        let a = decide(&cfg, &http, &base, &key, &t, &c).await;
        old.push(t0.elapsed().as_millis() as u64);
        let b = fast::decide_fast_first(&chain, &cfg, &http, &base, &key, &t, &c).await;
        new.push(b.ms);
        if b.quick.is_none() {
            sure += 1;
        }
        println!("{title}: Grok {} мс → {:?}{}; быстрый {} мс → {:?} ({})", old.last().unwrap(), a.model, a.error.as_deref().map(|e| format!(" [{e}]")).unwrap_or_default(), b.ms, b.model, b.quick.as_deref().unwrap_or("решил сам"));
    }
    println!("медиана: маршрутизатор {router} {} мс, быстрый путь ({model}) {} мс; решил сам {sure}/{}", median(old), median(new), tasks.len());
}
