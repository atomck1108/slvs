//! Эмбеддинги: без ключа — `None`, кеш считает только новые тексты, клиент BotHub на подделке
//! (без сети): тело запроса, разбор ответа, пауза после сбоя и таймаута.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::HeaderMap;
use axum::routing::post;
use serde_json::json;

use super::fake::{Bag, Broken};
use super::*;
use crate::board::tests::env_with;

#[tokio::test]
async fn without_key_there_is_no_embedder() {
    let e = env_with("merge", 3);
    assert!(
        get(&e.desk).await.is_none(),
        "ключа BotHub нет — без эмбеддингов, как раньше"
    );
    let st = status(&e.desk).await;
    assert_eq!(
        (
            st["key"].clone(),
            st["model"].clone(),
            st["dimensions"].clone()
        ),
        (json!(false), json!("text-embedding-3-small"), json!(512))
    );
}

#[test]
fn config_defaults_and_overrides() {
    let env = crate::config::ProcessEnv;
    let d = crate::bothub_usage::BothubConfig::from_config(&json!({}), &env);
    assert_eq!(
        (d.embed_model.as_str(), d.embed_dimensions, d.embeddings),
        ("text-embedding-3-small", Some(512), true)
    );
    let c = crate::bothub_usage::BothubConfig::from_config(
        &json!({ "embedModel": "bge-m3", "embedDimensions": null, "embeddings": false }),
        &env,
    );
    assert_eq!(
        (c.embed_model.as_str(), c.embed_dimensions, c.embeddings),
        ("bge-m3", None, false)
    );
}

#[tokio::test]
async fn cache_embeds_only_new_texts_and_survives_rewording() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("v.json");
    let bag = Bag::default();
    let texts: Vec<String> = vec![
        "сборка под Windows через pack-windows".into(),
        "облачко компаньона живёт секунды".into(),
    ];
    let v = vectors(&bag, &cache, Kind::Doc, &texts).await.unwrap();
    assert_eq!((v.len(), bag.texts()), (2, 2));
    // Те же тексты — ни одного пересчёта.
    let again = vectors(&bag, &cache, Kind::Doc, &texts).await.unwrap();
    assert_eq!(
        bag.texts(),
        2,
        "без изменений текста векторы не пересчитываются"
    );
    assert_eq!(v, again);
    // Другой вид — свои векторы, ключи вида Doc не трогаются.
    vectors(&bag, &cache, Kind::Same, &texts[..1])
        .await
        .unwrap();
    assert_eq!(bag.texts(), 3);
    // Текст переведён (#49) — один новый вектор, старый ключ выброшен.
    let changed = vec![
        texts[0].clone(),
        "the companion bubble lives for seconds".into(),
    ];
    vectors(&bag, &cache, Kind::Doc, &changed).await.unwrap();
    assert_eq!(bag.texts(), 4, "пересчитан только изменённый");
    let c = Cache::load(&cache);
    assert_eq!(
        c.items.keys().filter(|k| k.starts_with("d:")).count(),
        2,
        "сирота удалена"
    );
    assert_eq!(
        c.items.keys().filter(|k| k.starts_with("s:")).count(),
        1,
        "другой вид не тронут"
    );
    assert!(!c.items.contains_key(&key(Kind::Doc, &texts[1])));
}

#[tokio::test]
async fn model_change_resets_cache_and_failure_gives_none() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("v.json");
    let bag = Bag::default();
    let texts = vec!["урок".to_string()];
    vectors(&bag, &cache, Kind::Doc, &texts).await.unwrap();
    assert!(
        vectors(&Broken, &cache, Kind::Doc, &texts).await.is_none(),
        "другая модель не берёт чужие векторы, а сломанная — None"
    );
    assert_eq!(Cache::load(&cache).model, "bag", "сбой кеш не портит");
    assert!(one(&Broken, Kind::Query, "x").await.is_none());
}

#[test]
fn rank_orders_by_similarity() {
    let q = Bag::vector("скриншот окна Tauri на Linux");
    let docs = vec![
        Bag::vector("ключи CLIProxy в keys.env"),
        Bag::vector("окно Tauri на Linux: скриншот через инспектор"),
        Bag::vector("порт в тестах"),
    ];
    let r = rank(&q, &docs);
    assert_eq!(r[0].0, 1);
    assert!(r[0].1 > r[1].1);
    assert!((cosine(&q, &q) - 1.0).abs() < 1e-5);
}

#[test]
fn request_and_response_shapes() {
    let b = bothub::body(
        "text-embedding-3-small",
        Some(512),
        &["а".into(), "б".into()],
    );
    assert_eq!(
        b,
        json!({ "model": "text-embedding-3-small", "input": ["а", "б"], "dimensions": 512 })
    );
    assert!(bothub::body("bge-m3", None, &[])
        .get("dimensions")
        .is_none());
    let body = json!({ "data": [ { "index": 1, "embedding": [0.0, 2.0] }, { "index": 0, "embedding": [3.0, 4.0] } ] });
    assert_eq!(
        bothub::parse(&body, 2).unwrap(),
        vec![vec![0.6, 0.8], vec![0.0, 1.0]]
    );
    assert!(bothub::parse(&json!({ "data": [] }), 1).is_err());
    assert_eq!(bothub::clip("a\n\n b"), "a b");
    assert_eq!(
        redact("ключ sk-1 не подошёл", "sk-1"),
        "ключ *** не подошёл"
    );
}

/// Подделка BotHub `/embeddings`: отвечает векторами мешка слов, считает запросы; `fail` — 500,
/// `slow` — дольше таймаута.
async fn fake_bothub(
    mode: &'static str,
) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<Value>>>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Default::default();
    let (h, s) = (hits.clone(), seen.clone());
    let app = Router::new().route(
        "/v1/embeddings",
        post(move |headers: HeaderMap, Json(b): Json<Value>| {
            let (h, s) = (h.clone(), s.clone());
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                let mut b2 = b.clone();
                b2["auth"] = json!(headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default());
                s.lock().unwrap().push(b2);
                if mode == "slow" {
                    tokio::time::sleep(bothub::TIMEOUT + Duration::from_secs(2)).await;
                }
                if mode == "fail" {
                    return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": { "message": "упало у sk-test" } })));
                }
                let data: Vec<Value> = b["input"].as_array().unwrap().iter().enumerate().map(|(i, t)| json!({ "index": i, "embedding": Bag::vector(t.as_str().unwrap()) })).collect();
                (axum::http::StatusCode::OK, Json(json!({ "data": data, "model": b["model"] })))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, hits, seen)
}

#[tokio::test]
async fn bothub_client_batches_and_pauses_after_failure() {
    let (url, hits, seen) = fake_bothub("ok").await;
    let b = bothub::Bothub::new(
        reqwest::Client::new(),
        &format!("{url}/"),
        "sk-test",
        "text-embedding-3-small",
        Some(512),
    );
    assert_eq!(
        b.model(),
        "text-embedding-3-small@512",
        "размерность — часть имени в кеше"
    );
    let texts: Vec<String> = (0..70)
        .map(|i| format!("урок {i} про модуль m{i}"))
        .collect();
    let v = b.embed(Kind::Doc, &texts).await.unwrap();
    assert_eq!(v.len(), 70);
    assert_eq!(hits.load(Ordering::SeqCst), 2, "пачками по 64");
    let first = seen.lock().unwrap()[0].clone();
    assert_eq!(
        (
            first["model"].clone(),
            first["dimensions"].clone(),
            first["auth"].clone()
        ),
        (
            json!("text-embedding-3-small"),
            json!(512),
            json!("Bearer sk-test")
        )
    );
    assert!((cosine(&v[0], &v[0]) - 1.0).abs() < 1e-5);

    let (url, hits, _) = fake_bothub("fail").await;
    let b = bothub::Bothub::new(reqwest::Client::new(), &url, "sk-test", "m", None);
    let err = format!("{:#}", b.embed(Kind::Doc, &["x".into()]).await.unwrap_err());
    assert!(
        err.contains("HTTP 500") && !err.contains("sk-test"),
        "ключ не утекает: {err}"
    );
    assert!(b.paused(), "после сбоя — пауза");
    assert!(b.embed(Kind::Doc, &["x".into()]).await.is_err());
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "в паузе BotHub не спрашиваем"
    );
    let st = STATS.lock().unwrap().clone();
    assert!(st.last_error.unwrap_or_default().contains("HTTP 500"));
}

#[tokio::test]
async fn bothub_timeout_is_short() {
    let (url, _, _) = fake_bothub("slow").await;
    let b = bothub::Bothub::new(reqwest::Client::new(), &url, "k", "m", None);
    let t = Instant::now();
    assert!(b.embed(Kind::Query, &["x".into()]).await.is_err());
    assert!(
        t.elapsed() < bothub::TIMEOUT + Duration::from_secs(1),
        "не ждём дольше таймаута: {:?}",
        t.elapsed()
    );
}

/// Живой замер на BotHub с ключом панели (владелец; тест в сеть сам не ходит):
/// `SLVS_EMBED_LIVE_KEY=<ключ BotHub> cargo test -p desk-server --lib embed::tests::live -- --ignored --nocapture`
/// (`SLVS_EMBED_LIVE_MODEL`, `SLVS_EMBED_LIVE_URL` — по желанию). Печатает размерность, задержку пачки
/// из 20 уроков и одного запроса, сходство пересказа и разных уроков (калибровка [`SIMILAR`]).
#[tokio::test]
#[ignore]
async fn live() {
    let Ok(key) = std::env::var("SLVS_EMBED_LIVE_KEY") else {
        return;
    };
    let url = std::env::var("SLVS_EMBED_LIVE_URL")
        .unwrap_or_else(|_| crate::cliproxy_admin::bothub_sync::DEFAULT_BASE_URL.into());
    let model = std::env::var("SLVS_EMBED_LIVE_MODEL")
        .unwrap_or_else(|_| crate::bothub_usage::DEFAULT_EMBED_MODEL.into());
    let b = bothub::Bothub::new(
        reqwest::Client::new(),
        &url,
        &key,
        &model,
        Some(crate::bothub_usage::DEFAULT_EMBED_DIMENSIONS),
    );
    let lessons: Vec<String> = crate::board::brief::tests::TOPICS
        .iter()
        .map(|s| s.to_string())
        .collect();
    let t = Instant::now();
    let docs = b.embed(Kind::Doc, &lessons).await.unwrap();
    println!(
        "{model}: {} измерений; пачка из {} уроков — {} мс",
        docs[0].len(),
        lessons.len(),
        t.elapsed().as_millis()
    );
    let t = Instant::now();
    let q = b
        .embed(
            Kind::Query,
            &["Сделать скриншот окна Tauri на Linux под Xvfb".into()],
        )
        .await
        .unwrap();
    println!(
        "один запрос — {} мс; ближайший урок: {:?}",
        t.elapsed().as_millis(),
        rank(&q[0], &docs).first()
    );
    let mut pairs: Vec<f32> = vec![];
    for i in 0..docs.len() {
        for j in i + 1..docs.len() {
            pairs.push(cosine(&docs[i], &docs[j]));
        }
    }
    pairs.sort_by(|a, b| b.total_cmp(a));
    let para = b
        .embed(
            Kind::Same,
            &[
                lessons[4].clone(),
                crate::board::brief::tests::PARAPHRASE.into(),
            ],
        )
        .await
        .unwrap();
    println!(
        "разные уроки: максимум {:.3}, медиана {:.3}; пересказ {:.3}; порог SIMILAR {SIMILAR}",
        pairs[0],
        pairs[pairs.len() / 2],
        cosine(&para[0], &para[1])
    );
}
