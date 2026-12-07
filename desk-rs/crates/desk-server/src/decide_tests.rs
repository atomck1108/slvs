//! Модуль выбора: разбор ответа и `logprobs`, порог и цепочка решателей, быстрая модель через
//! подделку CLIProxy (с `logprobs`, без них, отказ от `logprobs`), живой замер (`#[ignore]`).

use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};

use super::*;
use crate::board::tests::env_board;

fn q3() -> Question {
    Question::new("Хозяин погладил по голове.", "Pick a line.", vec!["Мур!".into(), "Ой, щекотно!".into(), "Не трогай.".into()])
}

#[test]
fn answer_parsed_with_or_without_confidence() {
    assert_eq!(parse_answer("2 85", 3), Some((2, Some(0.85))));
    assert_eq!(parse_answer("`3 40`", 3), Some((3, Some(0.4))));
    assert_eq!(parse_answer("Option 1, 0.9", 3), Some((1, Some(0.9))));
    assert_eq!(parse_answer("1", 3), Some((1, None)));
    assert_eq!(parse_answer("0 70", 3), Some((0, Some(0.7))), "0 — ни один не подходит");
    assert_eq!(parse_answer("4 99", 3), None, "номера нет среди вариантов");
    assert_eq!(parse_answer("Мур!", 3), None, "фраза вместо номера");
    assert_eq!(parse_answer("2 150", 3), Some((2, Some(1.0))), "больше 100 — обрезается");
}

fn lp(first: &str, top: &[(&str, f64)]) -> Value {
    let top: Vec<Value> = top.iter().map(|(t, p)| json!({ "token": t, "logprob": p.ln() })).collect();
    json!({ "choices": [{ "message": { "content": "x" }, "logprobs": { "content": [
        { "token": first, "logprob": -0.1, "top_logprobs": top },
        { "token": " ", "logprob": -0.01, "top_logprobs": [] },
    ] } }] })
}

#[test]
fn confidence_from_logprobs() {
    // Выбор 2 из трёх: P(2)=0.6, P(1)=0.2, P(0)=0.1, прочее — не числа.
    let v = lp("2", &[("2", 0.6), ("1", 0.2), ("0", 0.1), ("Op", 0.1)]);
    let c = logprob_confidence(&v, 2, 3, Goal::Best).unwrap();
    assert!((c - 0.6 / 0.9).abs() < 1e-4, "доля выбранного среди номеров: {c}");
    let c = logprob_confidence(&v, 2, 3, Goal::AnyFits).unwrap();
    assert!((c - (1.0 - 0.1 / 0.9)).abs() < 1e-4, "годится любой — 1 − P(0): {c}");
    assert!(logprob_confidence(&v, 2, 1, Goal::Best).is_some_and(|c| (c - 0.6 / 0.9).abs() > 1e-4), "номера вне 0..=n не в счёт");
    // Номер разбит на токены («1» от «12») — для Best не вычислить.
    assert_eq!(logprob_confidence(&lp("1", &[("1", 0.9)]), 12, 20, Goal::Best), None);
    assert_eq!(logprob_confidence(&json!({ "choices": [{ "message": { "content": "2" } }] }), 2, 3, Goal::Best), None, "без logprobs");
    // `top_logprobs` нет — только сам токен.
    let v = json!({ "choices": [{ "logprobs": { "content": [{ "token": "1", "logprob": (0.7f64).ln() }] } }] });
    assert!((logprob_confidence(&v, 1, 3, Goal::Best).unwrap() - 1.0).abs() < 1e-4);
}

#[tokio::test]
async fn chain_escalates_below_threshold() {
    use fake::{Broken, Fixed};
    let low: Arc<Fixed> = Arc::new(Fixed::new(Some(0), 0.3));
    let high: Arc<Fixed> = Arc::new(Fixed::new(Some(2), 0.9));
    let chain: Vec<Arc<dyn Decider>> = vec![Arc::new(Broken), low.clone(), high.clone()];
    let v = decide(&chain, &q3(), THRESHOLD, Duration::from_secs(2)).await;
    assert!(v.sure && v.chosen() == Some(2), "решил первый уверенный: {v:?}");
    assert_eq!((low.calls(), high.calls()), (1, 1));
    assert!(v.errors[0].starts_with("broken: сломан"), "{:?}", v.errors);

    // Никто не уверен — лучший ответ есть, но верить ему нельзя.
    let mid: Arc<dyn Decider> = Arc::new(Fixed::new(Some(1), 0.5));
    let v = decide(&[low.clone() as Arc<dyn Decider>, mid], &q3(), THRESHOLD, Duration::from_secs(2)).await;
    assert!(!v.sure && v.chosen().is_none(), "{v:?}");
    assert_eq!(v.pick.as_ref().map(|p| (p.choice, p.confidence)), Some((Some(1), 0.5)), "самый уверенный из неуверенных");

    // Уверенное «ни один не подходит» — решение есть, варианта нет.
    let none: Arc<dyn Decider> = Arc::new(Fixed::new(None, 0.95));
    let v = decide(&[none], &q3(), THRESHOLD, Duration::from_secs(2)).await;
    assert!(v.sure && v.chosen().is_none());

    assert!(decide(&[high.clone() as Arc<dyn Decider>], &Question::default(), THRESHOLD, Duration::from_secs(2)).await.pick.is_none(), "без вариантов не спрашивает");
    assert!(decide(&[], &q3(), THRESHOLD, Duration::from_secs(2)).await.pick.is_none(), "пустая цепочка — решения нет");

    // Медленный решатель не держит дольше бюджета.
    let mut slow = Fixed::new(Some(0), 0.99);
    slow.delay = Duration::from_secs(5);
    let started = Instant::now();
    let v = decide(&[Arc::new(slow) as Arc<dyn Decider>], &q3(), THRESHOLD, Duration::from_millis(400)).await;
    assert!(v.pick.is_none() && started.elapsed() < Duration::from_secs(1), "{v:?}");
}

/// Подделка CLIProxy: отвечает `answer`; с `logprobs` — по `with_logprobs` (`None` — HTTP 400).
async fn fake_proxy(answer: &'static str, with_logprobs: Option<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen: Arc<Mutex<Vec<Value>>> = Default::default();
    let s2 = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let seen = s2.clone();
            let lp = with_logprobs.clone();
            async move {
                seen.lock().unwrap().push(body.clone());
                let mut r = json!({ "choices": [{ "message": { "role": "assistant", "content": answer }, "finish_reason": "stop" }] });
                if body.get("logprobs").is_some() {
                    match lp {
                        Some(l) => r["choices"][0]["logprobs"] = l,
                        None => return (axum::http::StatusCode::BAD_REQUEST, Json(json!({ "error": { "message": "logprobs is not supported" } }))),
                    }
                }
                (axum::http::StatusCode::OK, Json(r))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

/// Без локальной модели цепочка — быстрая модель CLIProxy; уверенность из logprobs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_local_model_decides_via_cliproxy_fast_model() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let lps = json!({ "content": [{ "token": "2", "logprob": -0.05, "top_logprobs": [{ "token": "2", "logprob": (0.8f64).ln() }, { "token": "0", "logprob": (0.1f64).ln() }, { "token": "1", "logprob": (0.1f64).ln() }] }] });
    let (url, seen) = fake_proxy("2 60", Some(lps)).await;
    std::fs::write(e._tmp.path().join(".cli-proxy-api/keys.env"), format!("CLIPROXY_CLIENT_KEY=c\nCLIPROXY_BASE_URL={url}\n")).unwrap();
    assert!(chain(&e.desk, &[]).is_empty(), "нет моделей и локальной — решать некому");
    let c = chain(&e.desk, &["mini".into()]);
    assert_eq!(c.iter().map(|d| d.name()).collect::<Vec<_>>(), ["llm:mini"]);
    let v = decide(&c, &q3(), THRESHOLD, Duration::from_secs(3)).await;
    let p = v.pick.clone().unwrap();
    assert!(v.sure && v.chosen() == Some(1), "вариант 2 — индекс 1: {v:?}");
    assert_eq!((p.source, p.by.as_str()), (Source::Logprobs, "mini"));
    assert!((p.confidence - 0.8).abs() < 1e-4, "из logprobs, а не самооценка 60: {}", p.confidence);
    let body = seen.lock().unwrap()[0].clone();
    assert_eq!((body["model"].clone(), body["logprobs"].clone(), body["temperature"].clone()), (json!("mini"), json!(true), json!(0)));
    assert!(body["max_tokens"].as_u64().unwrap() <= 16, "выбор — пара токенов, не генерация");
    assert!(body["messages"][1]["content"].as_str().unwrap().contains("3. Не трогай."));
}

/// Провайдер не знает `logprobs` — тот же запрос без них, уверенность — самооценка.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logprobs_refused_falls_back_to_self_report() {
    let (url, seen) = fake_proxy("3 45", None).await;
    let llm = Llm::new(reqwest::Client::new(), &url, "c", vec!["mini".into()]);
    let p = llm.choose(&q3(), Duration::from_secs(3)).await.unwrap();
    assert_eq!((p.choice, p.source), (Some(2), Source::SelfReport));
    assert!((p.confidence - 0.45).abs() < 1e-4);
    let bodies = seen.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2, "второй запрос — без logprobs");
    assert!(bodies[1].get("logprobs").is_none());
    let v = decide(&[Arc::new(llm) as Arc<dyn Decider>], &q3(), THRESHOLD, Duration::from_secs(3)).await;
    assert!(!v.sure, "45 < порога 60 — решает вызывающий");

    // Модель ответила фразой, а не номером — ошибка, следующая модель.
    let (url, _) = fake_proxy("Мур, хозяин!", None).await;
    let e = Llm::new(reqwest::Client::new(), &url, "c", vec!["chatty".into()]).choose(&q3(), Duration::from_secs(3)).await.unwrap_err();
    assert!(e.to_string().contains("не номер варианта"), "{e:#}");
}

/// Живой замер задержки выбора и генерации фразы касания (запускает хозяин, ключ из переменных):
/// `SLVS_LIVE_BASE_URL=http://127.0.0.1:8317 SLVS_LIVE_KEY=… SLVS_LIVE_MODEL=… cargo test -p desk-server
/// decide::tests::live_latency -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn live_latency() {
    let (Ok(base), Ok(key), Ok(model)) = (std::env::var("SLVS_LIVE_BASE_URL"), std::env::var("SLVS_LIVE_KEY"), std::env::var("SLVS_LIVE_MODEL")) else {
        panic!("нужны SLVS_LIVE_BASE_URL, SLVS_LIVE_KEY, SLVS_LIVE_MODEL");
    };
    let runs: usize = std::env::var("SLVS_LIVE_RUNS").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
    let http = reqwest::Client::new();
    let pool: Vec<String> = [
        "[happy] Мур, ещё-ещё!",
        "[shy] Ой, ну ты чего…",
        "[relaxed] Как приятно, хозяин.",
        "[happy] Гладь, не останавливайся!",
        "[surprised] Ай! Предупреждать надо!",
        "[relaxed] Мрр… так спокойно.",
        "[shy] Хи-хи, щекотно!",
        "[happy] Ты сегодня ласковый.",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let touch = crate::companion::touch_line::touch_text("head", "stroke", "pleasant", 55, "relaxed");
    let q = Question::new(touch.clone(), crate::companion::touch_line::PICK_TASK, pool).any_fits();
    let llm = Llm::new(http.clone(), &base, &key, vec![model.clone()]);
    let s = crate::companion::Settings::default();
    let gen = json!({ "model": model, "max_tokens": 240, "temperature": 1.0, "messages": [
        { "role": "system", "content": crate::companion::touch_line::system_prompt(&s, "") },
        { "role": "user", "content": touch } ] });
    let median = |mut v: Vec<u128>| {
        v.sort();
        v[v.len() / 2]
    };
    let (mut pick, mut make) = (Vec::new(), Vec::new());
    for _ in 0..runs {
        let t = Instant::now();
        let p = llm.choose(&q, Duration::from_secs(20)).await;
        pick.push(t.elapsed().as_millis());
        println!("выбор: {:?} за {} мс", p, t.elapsed().as_millis());
        let t = Instant::now();
        let r = crate::model_router::ask_full(&http, &base, &key, &gen, Duration::from_secs(20)).await;
        make.push(t.elapsed().as_millis());
        println!("генерация: {:?} за {} мс", r.map(|x| x.0), t.elapsed().as_millis());
    }
    println!("МЕДИАНА: выбор из запаса {} мс, генерация фразы {} мс ({model}, {runs} прогонов)", median(pick), median(make));
}

/// Рассуждающая модель: в 16 токенов ответ не влез (пусто, `finish_reason: length`) — повтор с запасом,
/// и дальше эта модель сразу спрашивается с запасом.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thinking_model_gets_room_to_answer() {
    let seen: Arc<Mutex<Vec<u64>>> = Default::default();
    let s2 = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let seen = s2.clone();
            async move {
                let room = body["max_tokens"].as_u64().unwrap();
                seen.lock().unwrap().push(room);
                let (content, finish) = if room <= 16 { (Value::Null, "length") } else { (json!("2 80"), "stop") };
                Json(json!({ "choices": [{ "message": { "role": "assistant", "content": content }, "finish_reason": finish }] }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let llm = Llm::new(reqwest::Client::new(), &url, "c", vec!["thinker-test-model".into()]);
    let p = llm.choose(&q3(), Duration::from_secs(5)).await.unwrap();
    assert_eq!((p.choice, p.source), (Some(1), Source::SelfReport));
    assert_eq!(*seen.lock().unwrap(), [16, 400]);
    llm.choose(&q3(), Duration::from_secs(5)).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [16, 400, 400], "второй раз — сразу с запасом");
}
