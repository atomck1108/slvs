//! Распознавание речи: умолчания, состояние движков без ключей, поддельный whisper.cpp (временный
//! файл удаляется), поддельный OpenAI-совместимый сервер, ключ не попадает в ответы API.

use axum::body::Body;
use axum::http::Request;
use axum::response::IntoResponse;
use axum::Router;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;
use crate::board::tests::env_board;

const SECRET: &str = "sk-stt-secret-0123456789";

async fn call(app: &Router, req: Request<Body>) -> (u16, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 22).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())))
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()
}

fn post_wav(wav: Vec<u8>) -> Request<Body> {
    Request::post("/api/companion/stt/recognize").header("content-type", "audio/wav").body(Body::from(wav)).unwrap()
}

/// WAV PCM16 моно 16 кГц длиной `ms`.
fn wav(ms: u32) -> Vec<u8> {
    let n = 16 * ms;
    let data: Vec<u8> = (0..n).flat_map(|i| (((i % 40) as i16 - 20) * 300).to_le_bytes()).collect();
    let mut b = b"RIFF".to_vec();
    b.extend((36 + data.len() as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(16000u32.to_le_bytes());
    b.extend(32000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((data.len() as u32).to_le_bytes());
    b.extend(data);
    b
}

#[test]
fn defaults_and_pure_helpers() {
    // По умолчанию — локальный whisper.cpp; вкл/выкл разговора на сервере нет (он на устройстве, выкл).
    let d = SttSettings::default();
    assert_eq!((d.engine.as_str(), d.model.as_str()), ("whisper", ""));
    assert!(d.is_default());
    let raw = serde_json::to_value(&d).unwrap();
    assert!(raw.get("enabled").is_none(), "{raw}");
    assert_eq!(super::super::Settings::default().stt, d);
    let n = normalize(SttSettings { engine: "nope".into(), model: " small-q5_1/../x ".into() });
    assert_eq!((n.engine.as_str(), n.model.as_str()), ("whisper", "small-q5_1..x"));

    assert_eq!(wav_seconds(&wav(1500)), Some(1.5));
    assert_eq!(wav_seconds(b"not a wav at all"), None);
    assert_eq!(clean_transcript(" Привет,  компаньон! [BLANK_AUDIO]\n"), "Привет, компаньон!");
    assert_eq!(clean_transcript("[музыка] (смех)"), "");
    assert_eq!(clean_transcript(" Продолжение следует..."), "", "галлюцинация whisper на тишине");
    assert_eq!(clean_transcript("Субтитры сделал DimaTorzok"), "");
    assert_eq!(clean_transcript("Спасибо, всё понятно"), "Спасибо, всё понятно");
    assert_eq!(clean_transcript(" ... "), "");

    let args = whisper_args(Path::new("/m/ggml-small.bin"), Path::new("/t/a.wav"), 32);
    assert_eq!(args, ["-m", "/m/ggml-small.bin", "-f", "/t/a.wav", "-l", "ru", "-nt", "-np", "-t", "8"]);
    let body = String::from_utf8(multipart("B", &[("model", "whisper-1"), ("language", "ru")], b"RIFFxxxxWAVE")).unwrap();
    assert!(body.starts_with("--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n"), "{body}");
    assert!(body.contains("name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFxxxxWAVE\r\n--B--\r\n"), "{body}");

    assert!(asset_for("linux", "x86_64").is_some() && asset_for("windows", "x86_64").is_some());
    assert_eq!(asset_for("macos", "aarch64"), None);
    assert!(whisper_hint("macos", "aarch64").contains("brew install whisper-cpp"));
    assert!(whisper_hint("linux", "x86_64").contains("Скачать распознавание"));
    assert!(whisper_hint("freebsd", "x86_64").contains(BIN_VAR));
    assert!(MODELS.iter().any(|(n, ..)| *n == DEFAULT_MODEL));
}

#[test]
fn models_ranked_best_first() {
    let dir = tempfile::tempdir().unwrap();
    let m = models_dir(dir.path());
    std::fs::create_dir_all(&m).unwrap();
    for f in ["ggml-tiny-q5_1.bin", "ggml-small-q5_1.bin", "ggml-base.bin", "notes.txt", "ggml-x.part"] {
        std::fs::write(m.join(f), b"x").unwrap();
    }
    assert_eq!(whisper_models(dir.path()), ["small-q5_1", "base", "tiny-q5_1"]);
}

#[tokio::test]
async fn settings_and_status_without_secrets() {
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let keys = e.desk.env.home().join(".cli-proxy-api/keys.env");
    std::fs::write(&keys, format!("CLIPROXY_CLIENT_KEY=c\n{KEY_VAR}={SECRET}\n{URL_VAR}=https://stt.example.com/v1/{SECRET}\n")).unwrap();
    let app = super::super::routes().with_state(e.desk.clone());

    let (st, v) = call(&app, Request::get("/api/companion/stt").body(Body::empty()).unwrap()).await;
    assert_eq!(st, 200);
    assert!(!v.to_string().contains(SECRET), "ключ не в ответе: {v}");
    assert_eq!(v["engine"], "whisper");
    assert_eq!((v["engines"]["openai"]["ready"].as_bool(), v["engines"]["openai"]["host"].as_str()), (Some(true), Some("https://stt.example.com")));
    assert_eq!(v["engines"]["whisper"]["defaultModel"], DEFAULT_MODEL);

    let (st, _) = call(&app, post_json("/api/companion/stt", json!({ "engine": "wat" }))).await;
    assert_eq!(st, 400);
    let (st, v) = call(&app, post_json("/api/companion/stt", json!({ "engine": "browser" }))).await;
    assert_eq!((st, v["engine"].as_str()), (200, Some("browser")));
    let (_, c) = call(&app, Request::get("/api/companion").body(Body::empty()).unwrap()).await;
    assert_eq!(c["stt"]["engine"], "browser");
    // Браузерный движок сервер не слушает — понятная ошибка; не WAV — тоже.
    let (st, v) = call(&app, post_wav(wav(300))).await;
    assert_eq!(st, 502);
    assert!(v["error"].as_str().unwrap_or_default().contains("в самой странице"), "{v}");
    let (st, v) = call(&app, post_wav(b"hello".to_vec())).await;
    assert_eq!(st, 502);
    assert!(v["error"].as_str().unwrap_or_default().contains("WAV"), "{v}");
}

#[cfg(unix)]
#[tokio::test]
async fn whisper_engine_runs_cli_and_removes_temp_audio() {
    use std::os::unix::fs::PermissionsExt as _;
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let dd = e.desk.paths.data_dir.clone();
    let app = super::super::routes().with_state(e.desk.clone());

    // Без программы и модели — понятное сообщение (если в PATH нет своего whisper-cli).
    if whisper_binary(&*e.desk.env, &dd).is_none() {
        let (st, v) = call(&app, post_wav(wav(500))).await;
        assert_eq!(st, 502);
        assert!(v["error"].as_str().unwrap_or_default().contains("whisper.cpp не найден"), "{v}");
    }

    let bin_dir = root(&dd).join("whisper");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(models_dir(&dd)).unwrap();
    let args = dd.join("args.txt");
    let seen = dd.join("seen.txt");
    // Поддельный whisper-cli: аргументы и копия звука — в файлы, текст — в stdout.
    let script = format!(
        "#!/bin/sh\necho \"$@\" > '{}'\nf=''\nwhile [ $# -gt 0 ]; do [ \"$1\" = -f ] && f=\"$2\"; shift; done\necho \"$f\" > '{}'\nhead -c 4 \"$f\" >> '{}'\nprintf ' Привет, компаньон!\\n [BLANK_AUDIO]\\n'\n",
        args.display(),
        seen.display(),
        seen.display()
    );
    let bin = bin_dir.join("whisper-cli");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (st, v) = call(&app, post_wav(wav(500))).await;
    assert_eq!(st, 502, "без модели: {v}");
    assert!(v["error"].as_str().unwrap_or_default().contains("Нет модели whisper"), "{v}");

    std::fs::write(models_dir(&dd).join("ggml-base-q5_1.bin"), b"m").unwrap();
    let (st, v) = call(&app, post_wav(wav(800))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["text"].as_str(), v["engine"].as_str()), (Some("Привет, компаньон!"), Some("whisper")));
    let a = std::fs::read_to_string(&args).unwrap();
    assert!(a.contains("-l ru") && a.contains("ggml-base-q5_1.bin") && a.contains("-nt"), "{a}");
    let s = std::fs::read_to_string(&seen).unwrap();
    let tmp = s.lines().next().unwrap_or_default();
    assert!(s.contains("RIFF"), "whisper получил WAV: {s}");
    assert!(!Path::new(tmp).exists(), "временный звук удалён: {tmp}");
    let st = json_status(&app).await;
    assert_eq!(st["engines"]["whisper"]["ready"], true);
    assert_eq!(st["engines"]["whisper"]["model"], "ggml-base-q5_1.bin");

    // Слишком длинная фраза — отказ до запуска программы.
    let (st, v) = call(&app, post_wav(wav((MAX_SECONDS as u32 + 1) * 1000))).await;
    assert_eq!(st, 502);
    assert!(v["error"].as_str().unwrap_or_default().contains("длиннее"), "{v}");

    // Программа упала — понятная ошибка с последней строкой stderr.
    std::fs::write(&bin, "#!/bin/sh\necho 'error: failed to load model' >&2\nexit 2\n").unwrap();
    let (st, v) = call(&app, post_wav(wav(500))).await;
    assert_eq!(st, 502);
    let err = v["error"].as_str().unwrap_or_default();
    assert!(err.contains("whisper.cpp завершился") && err.contains("failed to load model"), "{err}");
}

async fn json_status(app: &Router) -> Value {
    call(app, Request::get("/api/companion/stt").body(Body::empty()).unwrap()).await.1
}

#[tokio::test]
async fn openai_engine_sends_multipart_and_hides_key() {
    use axum::routing::post as axum_post;
    let upstream = Router::new().route(
        "/v1/audio/transcriptions",
        axum_post(|headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
            let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let ct = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let text = String::from_utf8_lossy(&body).into_owned();
            if auth != format!("Bearer {SECRET}") || text.contains("name=\"model\"\r\n\r\nfail") {
                return (axum::http::StatusCode::UNAUTHORIZED, format!("{{\"error\":{{\"message\":\"Incorrect API key {SECRET}\"}}}}")).into_response();
            }
            assert!(ct.starts_with("multipart/form-data; boundary=slvs-"), "{ct}");
            assert!(text.contains("name=\"language\"\r\n\r\nru") && text.contains("name=\"model\"\r\n\r\nstt-x") && text.contains("RIFF"), "{text}");
            axum::Json(json!({ "text": "Как дела у задач?" })).into_response()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

    // Без своих SLVS_STT_* — ключ и адрес облачного голоса.
    let e = env_board("merge", 3, json!({}), json!({}), json!({}));
    let keys = e.desk.env.home().join(".cli-proxy-api/keys.env");
    std::fs::write(&keys, format!("CLIPROXY_CLIENT_KEY=c\n{}={SECRET}\n{}=http://127.0.0.1:{port}/v1/\n{MODEL_VAR}=stt-x\n", voice::KEY_VAR, voice::URL_VAR)).unwrap();
    let app = super::super::routes().with_state(e.desk.clone());
    call(&app, post_json("/api/companion/stt", json!({ "engine": "openai" }))).await;

    let (st, v) = call(&app, post_wav(wav(700))).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["text"], "Как дела у задач?");

    std::fs::write(&keys, format!("CLIPROXY_CLIENT_KEY=c\n{KEY_VAR}={SECRET}\n{URL_VAR}=http://127.0.0.1:{port}/v1\n{MODEL_VAR}=fail\n")).unwrap();
    let (st, v) = call(&app, post_wav(wav(700))).await;
    let text = v.to_string();
    assert_eq!(st, 502);
    assert!(text.contains("HTTP 401") && text.contains("***") && !text.contains(SECRET), "{text}");

    // Без ключа — понятное сообщение.
    std::fs::write(&keys, "CLIPROXY_CLIENT_KEY=c\n").unwrap();
    let (st, v) = call(&app, post_wav(wav(700))).await;
    assert_eq!(st, 502);
    assert!(v["error"].as_str().unwrap_or_default().contains(KEY_VAR), "{v}");
}
