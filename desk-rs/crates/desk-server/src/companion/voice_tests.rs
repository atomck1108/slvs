//! Голос компаньона: настройки, состояние движков без ключей, синтез поддельным Piper и
//! поддельным OpenAI-совместимым сервером, ключ не попадает в ответы API.

use axum::body::Body;
use axum::http::Request;
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;
use crate::board::tests::env_board;

const SECRET: &str = "sk-test-secret-0123456789";

async fn call(app: &Router, req: Request<Body>) -> (u16, String, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    (status, ct, bytes.to_vec())
}

fn json_of(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

fn post(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()
}

/// Короткий WAV PCM16 моно.
fn wav() -> Vec<u8> {
    let data: Vec<u8> = [0i16, 1000, -1000, 0].iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut b = b"RIFF".to_vec();
    b.extend((36 + data.len() as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(22050u32.to_le_bytes());
    b.extend((22050u32 * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    b
}

#[test]
fn pure_helpers() {
    assert_eq!(VoiceSettings::default().engine, "piper");
    assert!(VoiceSettings::default().is_default());
    let n = normalize(VoiceSettings { engine: "nope".into(), voice: "  nova ".into(), rate: 9.0 });
    assert_eq!((n.engine.as_str(), n.voice.as_str(), n.rate), ("piper", "nova", RATE_MAX));
    assert_eq!(normalize(VoiceSettings { rate: f32::NAN, ..Default::default() }).rate, 1.0);
    assert_eq!(speech_text("  Привет,\nхозяин!  ").unwrap(), "Привет, хозяин!", "одна строка для Piper");
    assert!(speech_text(" \n ").is_err());
    assert!(speech_text(&"а".repeat(MAX_TEXT + 1)).is_err());
    assert_eq!(host_of("https://user:pw@api.example.com/v1?key=abc"), "https://api.example.com");
    assert_eq!(redact(&format!("bad key {SECRET}!"), Some(SECRET)), "bad key ***!");
    assert!(is_wav(&wav()) && !is_wav(b"{\"error\":1}"));
    let args = piper_args(Path::new("/v/x.onnx"), Path::new("/t/o.wav"), 2.0);
    assert_eq!(args, ["-m", "/v/x.onnx", "-f", "/t/o.wav", "--length_scale", "0.500"]);
    assert!(asset_for("linux", "x86_64").is_some() && asset_for("windows", "x86_64").is_some());
    assert_eq!(asset_for("macos", "aarch64"), None, "macOS — piper-tts в venv: в архиве релиза нет библиотек");
}

#[tokio::test]
async fn settings_and_status_without_secrets() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let keys = e.desk.env.home().join(".cli-proxy-api/keys.env");
    std::fs::write(&keys, format!("CLIPROXY_CLIENT_KEY=c\n{KEY_VAR}={SECRET}\n{URL_VAR}=https://tts.example.com/v1/{SECRET}\n")).unwrap();
    let app = super::super::routes().with_state(e.desk.clone());

    let (st, _, b) = call(&app, Request::get("/api/companion/voice").body(Body::empty()).unwrap()).await;
    let text = String::from_utf8_lossy(&b).into_owned();
    assert_eq!(st, 200);
    assert!(!text.contains(SECRET), "ключ не в ответе: {text}");
    let v = json_of(&b);
    assert_eq!((v["engine"].as_str(), v["engines"]["openai"]["ready"].as_bool()), (Some("piper"), Some(true)));
    assert_eq!(v["engines"]["openai"]["host"], "https://tts.example.com");

    let (st, _, b) = call(&app, post("/api/companion/voice", json!({ "engine": "wat" }))).await;
    assert_eq!(st, 400, "{}", String::from_utf8_lossy(&b));
    let (st, _, b) = call(&app, post("/api/companion/voice", json!({ "engine": "openai", "voice": "shimmer", "rate": 1.3 }))).await;
    assert_eq!(st, 200);
    let v = json_of(&b);
    assert_eq!((v["engine"].as_str(), v["voice"].as_str()), (Some("openai"), Some("shimmer")));
    assert!((v["rate"].as_f64().unwrap() - 1.3).abs() < 1e-6);
    // Настройки голоса — в общем ответе компаньона; вкл/выкл там нет (он на устройстве).
    let (_, _, b) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    let c = json_of(&b);
    assert_eq!(c["voice"]["engine"], "openai");
    assert!(c["voice"].get("enabled").is_none());
    let (st, _, b) = call(&app, post("/api/companion/voice/say", json!({ "text": "x", "engine": "browser" }))).await;
    assert_eq!(st, 502, "браузерный движок сервер не озвучивает: {}", String::from_utf8_lossy(&b));
}

#[cfg(unix)]
#[tokio::test]
async fn piper_engine_synthesizes_via_stdin() {
    use std::os::unix::fs::PermissionsExt as _;
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let dd = e.desk.paths.data_dir.clone();
    let app = super::super::routes().with_state(e.desk.clone());

    let (st, _, b) = call(&app, post("/api/companion/voice/say", json!({ "text": "Привет" }))).await;
    let err = json_of(&b)["error"].as_str().unwrap_or_default().to_string();
    if piper_binary(&*e.desk.env, &dd).is_none() {
        assert_eq!(st, 502);
        assert!(err.contains("Скачать голос"), "понятное сообщение: {err}");
    }

    let bin_dir = root(&dd).join("piper");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(voices_dir(&dd)).unwrap();
    std::fs::write(voices_dir(&dd).join(format!("{DEFAULT_PIPER_VOICE}.onnx")), b"m").unwrap();
    std::fs::write(voices_dir(&dd).join(format!("{DEFAULT_PIPER_VOICE}.onnx.json")), b"{}").unwrap();
    let sample = dd.join("sample.wav");
    std::fs::write(&sample, wav()).unwrap();
    let said = dd.join("said.txt");
    let args = dd.join("args.txt");
    // Поддельный Piper: текст из stdin и аргументы — в файлы, звук — в `-f`.
    let script = format!(
        "#!/bin/sh\necho \"$@\" > '{}'\ncat > '{}'\nout=''\nwhile [ $# -gt 0 ]; do [ \"$1\" = -f ] && out=\"$2\"; shift; done\ncp '{}' \"$out\"\n",
        args.display(),
        said.display(),
        sample.display()
    );
    let bin = bin_dir.join("piper");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (st, ct, b) = call(&app, post("/api/companion/voice/say", json!({ "text": "Привет,\n хозяин!", "rate": 1.25 }))).await;
    assert_eq!((st, ct.as_str()), (200, "audio/wav"), "{}", String::from_utf8_lossy(&b));
    assert_eq!(b, wav());
    assert_eq!(std::fs::read_to_string(&said).unwrap(), "Привет, хозяин!\n", "текст — через stdin одной строкой");
    let a = std::fs::read_to_string(&args).unwrap();
    assert!(a.contains("--length_scale 0.800") && a.contains(&format!("{DEFAULT_PIPER_VOICE}.onnx")), "{a}");
    let v = json_of(&call(&app, Request::get("/api/companion/voice").body(Body::empty()).unwrap()).await.2);
    assert_eq!(v["engines"]["piper"]["ready"], true);
    assert_eq!(v["engines"]["piper"]["voices"], json!([DEFAULT_PIPER_VOICE]));

    // Piper упал — понятная ошибка, без текста реплики.
    std::fs::write(&bin, "#!/bin/sh\ncat >/dev/null\necho 'boom: model broken' >&2\nexit 3\n").unwrap();
    let (st, _, b) = call(&app, post("/api/companion/voice/say", json!({ "text": "секретная фраза" }))).await;
    let err = json_of(&b)["error"].as_str().unwrap_or_default().to_string();
    assert_eq!(st, 502);
    assert!(err.contains("Piper") && err.contains("boom") && !err.contains("секретная"), "{err}");
}

#[tokio::test]
async fn openai_engine_uses_key_but_never_returns_it() {
    use axum::routing::post as axum_post;
    let upstream = Router::new().route(
        "/v1/audio/speech",
        axum_post(|headers: axum::http::HeaderMap, body: String| async move {
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let req: Value = serde_json::from_str(&body).unwrap_or_default();
            if auth != format!("Bearer {SECRET}") || req["input"] == "fail" {
                // Чужой сервис повторяет ключ в ошибке — наружу он уйти не должен.
                return (axum::http::StatusCode::UNAUTHORIZED, format!("{{\"error\":{{\"message\":\"Incorrect API key {SECRET}\"}}}}")).into_response();
            }
            assert_eq!((req["response_format"].as_str(), req["voice"].as_str(), req["model"].as_str()), (Some("wav"), Some("nova"), Some("tts-x")));
            ([("content-type", "audio/wav")], wav()).into_response()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let keys = e.desk.env.home().join(".cli-proxy-api/keys.env");
    std::fs::write(&keys, format!("CLIPROXY_CLIENT_KEY=c\n{KEY_VAR}={SECRET}\n{URL_VAR}=http://127.0.0.1:{port}/v1/\n{MODEL_VAR}=tts-x\n")).unwrap();
    let app = super::super::routes().with_state(e.desk.clone());
    call(&app, post("/api/companion/voice", json!({ "engine": "openai" }))).await;

    let (st, ct, b) = call(&app, post("/api/companion/voice/say", json!({ "text": "Привет" }))).await;
    assert_eq!((st, ct.as_str()), (200, "audio/wav"), "{}", String::from_utf8_lossy(&b));
    assert_eq!(b, wav());

    let (st, _, b) = call(&app, post("/api/companion/voice/say", json!({ "text": "fail" }))).await;
    let text = String::from_utf8_lossy(&b).into_owned();
    assert_eq!(st, 502);
    assert!(text.contains("HTTP 401") && text.contains("***") && !text.contains(SECRET), "{text}");
}
