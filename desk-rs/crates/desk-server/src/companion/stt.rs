//! Разговор голосом: распознавание речи хозяина (русский). Панель сама пишет звук микрофона в WAV
//! 16 кГц моно (`web/src/companion/talk.ts`) и шлёт его сюда; распознанный текст уходит куратору
//! обычным сообщением. Включает разговор владелец сам, на каждом устройстве (по умолчанию выключен);
//! здесь — только движки и их настройки.
//!
//! Движки:
//! - `whisper` (по умолчанию) — локальный whisper.cpp: программа `whisper-cli` из `SLVS_WHISPER_BIN`,
//!   скачанная в `DATA_DIR/companion/stt/whisper/` (релиз ggml-org/whisper.cpp для Linux x64/arm64 и
//!   Windows x64) или из `PATH` (macOS: `brew install whisper-cpp`); модель `ggml-*.bin` в
//!   `DATA_DIR/companion/stt/models/` или `SLVS_WHISPER_MODEL`. Звук — во временный файл, который
//!   удаляется сразу после распознавания.
//! - `openai` — любой OpenAI-совместимый `/v1/audio/transcriptions`: адрес `SLVS_STT_BASE_URL`, ключ
//!   `SLVS_STT_API_KEY`, модель `SLVS_STT_MODEL` (без своих — те же адрес и ключ, что у облачного
//!   голоса `SLVS_TTS_*`) — из окружения или `keys.env` CLIProxy. Ключ не покидает сервер.
//! - `browser` — Web Speech самой страницы (сервер не участвует; в WebKitGTK его нет).
//!
//! В журнал не пишем ни звук, ни распознанный текст, ни ключи — только длительность и время.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use axum::body::Bytes;
use axum::extract::State;
use axum::Json;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::voice::{self, exe, host_of, redact, sha256_hex, TempWav};
use crate::app::{ApiError, AppState};
use crate::config::Env;
use crate::types::DeskEvent;

pub const ENGINES: [&str; 3] = ["whisper", "openai", "browser"];
/// Самая длинная фраза, с: панель режет запись на 30 с, здесь — с запасом.
pub const MAX_SECONDS: f32 = 60.0;
/// Предел тела запроса (60 с WAV 16 кГц 16 бит ≈ 1,9 МБ; облачному можно и 48 кГц).
pub const MAX_AUDIO: usize = 12 * 1024 * 1024;
pub const BIN_VAR: &str = "SLVS_WHISPER_BIN";
pub const MODEL_PATH_VAR: &str = "SLVS_WHISPER_MODEL";
pub const KEY_VAR: &str = "SLVS_STT_API_KEY";
pub const URL_VAR: &str = "SLVS_STT_BASE_URL";
pub const MODEL_VAR: &str = "SLVS_STT_MODEL";
const OPENAI_DEFAULT_URL: &str = "https://api.openai.com/v1";
const OPENAI_DEFAULT_MODEL: &str = "whisper-1";
const RECOGNIZE_TIMEOUT: Duration = Duration::from_secs(120);

/// Модели whisper.cpp, которые умеет скачать панель (`ggml-<имя>.bin`, SHA-256 из Hugging Face).
pub const MODELS: [(&str, &str, u64); 3] = [
    ("small-q5_1", "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb", 190_085_487),
    ("base-q5_1", "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898", 59_707_625),
    ("tiny-q5_1", "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7", 32_152_673),
];
/// Модель по умолчанию: small — приемлемый русский на процессоре (≈190 МБ).
pub const DEFAULT_MODEL: &str = "small-q5_1";
const MODELS_BASE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";
const WHISPER_RELEASE: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/";

/// Настройки распознавания, общие для устройств (вкл/выкл и режим — на устройстве, в браузере).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SttSettings {
    pub engine: String,
    /// Модель whisper.cpp (`ggml-<model>.bin`; пусто — лучшая из установленных).
    pub model: String,
}

impl Default for SttSettings {
    fn default() -> Self {
        SttSettings { engine: "whisper".into(), model: String::new() }
    }
}

impl SttSettings {
    pub fn is_default(&self) -> bool {
        *self == SttSettings::default()
    }
}

pub fn root(data_dir: &Path) -> PathBuf {
    super::dir(data_dir).join("stt")
}

fn models_dir(data_dir: &Path) -> PathBuf {
    root(data_dir).join("models")
}

/// Привести настройки к допустимым.
pub fn normalize(mut s: SttSettings) -> SttSettings {
    if !ENGINES.contains(&s.engine.as_str()) {
        s.engine = SttSettings::default().engine;
    }
    s.model = s.model.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(60).collect();
    s
}

/// Программа whisper.cpp: `SLVS_WHISPER_BIN`, скачанная или `whisper-cli` из `PATH`.
pub fn whisper_binary(env: &(dyn Env + Sync), data_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = env.var(BIN_VAR).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let own = root(data_dir).join("whisper").join(exe("whisper-cli"));
    if own.is_file() {
        return Some(own);
    }
    desk_claude::command::which(std::ffi::OsStr::new("whisper-cli"))
}

/// Установленные модели (`models/ggml-<имя>.bin`), лучшие первыми.
pub fn whisper_models(data_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(models_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_prefix("ggml-")?.strip_suffix(".bin")?.to_string();
            e.path().is_file().then_some(stem)
        })
        .collect();
    out.sort_by_key(|m| (model_rank(m), m.clone()));
    out
}

/// Порядок выбора модели «по умолчанию»: точнее — раньше, но не самые тяжёлые.
fn model_rank(m: &str) -> usize {
    const ORDER: [&str; 6] = ["large-v3-turbo", "medium", "small", "base", "tiny", "large"];
    ORDER.iter().position(|p| m.starts_with(p)).unwrap_or(ORDER.len())
}

/// Файл модели: `SLVS_WHISPER_MODEL`, выбранная или лучшая из установленных.
pub fn model_path(env: &(dyn Env + Sync), data_dir: &Path, s: &SttSettings) -> Option<PathBuf> {
    if let Some(p) = env.var(MODEL_PATH_VAR).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let models = whisper_models(data_dir);
    let pick = if models.contains(&s.model) { Some(s.model.clone()) } else { models.into_iter().next() };
    pick.map(|m| models_dir(data_dir).join(format!("ggml-{m}.bin")))
}

fn openai_key(env: &(dyn Env + Sync)) -> Option<String> {
    crate::cliproxy::env_or_keys(env, KEY_VAR).or_else(|| crate::cliproxy::env_or_keys(env, voice::KEY_VAR))
}

fn openai_url(env: &(dyn Env + Sync)) -> String {
    crate::cliproxy::env_or_keys(env, URL_VAR)
        .or_else(|| crate::cliproxy::env_or_keys(env, voice::URL_VAR))
        .unwrap_or_else(|| OPENAI_DEFAULT_URL.into())
        .trim_end_matches('/')
        .to_string()
}

fn openai_model(env: &(dyn Env + Sync)) -> String {
    crate::cliproxy::env_or_keys(env, MODEL_VAR).unwrap_or_else(|| OPENAI_DEFAULT_MODEL.into())
}

/// Что сказать, когда whisper.cpp не найден: по системе.
pub fn whisper_hint(os: &str, arch: &str) -> String {
    let get = if asset_for(os, arch).is_some() {
        "нажмите «Скачать распознавание»".to_string()
    } else if os == "macos" {
        "поставьте его: brew install whisper-cpp".to_string()
    } else {
        "соберите или поставьте whisper.cpp (программа whisper-cli)".to_string()
    };
    format!("whisper.cpp не найден: {get} или укажите путь в {BIN_VAR}")
}

// ---------- WAV ----------

/// Длительность WAV PCM, с (`None` — не WAV или странный заголовок).
pub fn wav_seconds(b: &[u8]) -> Option<f32> {
    if !voice::is_wav(b) {
        return None;
    }
    let mut at = 12;
    let mut byte_rate = 0u32;
    while at + 8 <= b.len() {
        let id = &b[at..at + 4];
        let size = u32::from_le_bytes(b[at + 4..at + 8].try_into().ok()?) as usize;
        let body = at + 8;
        if id == b"fmt " && body + 12 <= b.len() {
            byte_rate = u32::from_le_bytes(b[body + 8..body + 12].try_into().ok()?);
        } else if id == b"data" {
            if byte_rate == 0 {
                return None;
            }
            let len = if size == 0 || body + size > b.len() { b.len() - body } else { size };
            return Some(len as f32 / byte_rate as f32);
        }
        at = body + size + (size & 1);
    }
    None
}

// ---------- Текст ----------

/// Фразы-«галлюцинации» whisper на тишине и шуме (русские субтитры из обучающих данных).
const HALLUCINATIONS: [&str; 8] = [
    "продолжение следует",
    "субтитры сделал",
    "субтитры создавал",
    "субтитры подогнал",
    "редактор субтитров",
    "dimatorzok",
    "спасибо за просмотр",
    "подписывайтесь на канал",
];

/// Распознанный текст: без пометок `[BLANK_AUDIO]`, `(музыка)`, без «субтитров» на тишине.
pub fn clean_transcript(raw: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for c in raw.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let text = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_lowercase();
    if HALLUCINATIONS.iter().any(|h| lower.contains(h)) {
        return String::new();
    }
    let core: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    if core.is_empty() {
        return String::new();
    }
    text
}

// ---------- Распознавание ----------

/// Распознавание по одному: whisper.cpp занимает все ядра.
static TURN: Lazy<tokio::sync::Semaphore> = Lazy::new(|| tokio::sync::Semaphore::new(1));

/// Распознать WAV движком `s` (кроме `browser`): текст (пустой — ничего не расслышано).
pub async fn recognize(env: &(dyn Env + Sync), data_dir: &Path, http: &reqwest::Client, s: &SttSettings, wav: &[u8]) -> Result<String, String> {
    let secs = wav_seconds(wav).ok_or("Нужен звук WAV (PCM)")?;
    if secs > MAX_SECONDS {
        return Err(format!("Фраза длиннее {} с", MAX_SECONDS as u32));
    }
    let _turn = TURN.acquire().await.map_err(|_| "Распознавание занято".to_string())?;
    let started = Instant::now();
    let res = match s.engine.as_str() {
        "whisper" => whisper_recognize(env, data_dir, s, wav).await,
        "openai" => openai_recognize(env, http, wav).await,
        "browser" => Err("Движок «Браузер» распознаёт в самой странице, сервер его не слушает".into()),
        other => Err(format!("Нет движка «{other}»")),
    };
    match &res {
        Ok(t) => tracing::info!("распознавание {}: {secs:.1} с звука → {} симв. за {} мс", s.engine, t.chars().count(), started.elapsed().as_millis()),
        Err(e) => tracing::warn!("распознавание {}: {e}", s.engine),
    }
    res.map(|t| clean_transcript(&t))
}

/// Аргументы whisper-cli: русский, без отметок времени и служебной печати.
pub fn whisper_args(model: &Path, wav: &Path, threads: usize) -> Vec<String> {
    vec![
        "-m".into(),
        model.to_string_lossy().into_owned(),
        "-f".into(),
        wav.to_string_lossy().into_owned(),
        "-l".into(),
        "ru".into(),
        "-nt".into(),
        "-np".into(),
        "-t".into(),
        threads.clamp(1, 8).to_string(),
    ]
}

async fn whisper_recognize(env: &(dyn Env + Sync), data_dir: &Path, s: &SttSettings, wav: &[u8]) -> Result<String, String> {
    let bin = whisper_binary(env, data_dir).ok_or_else(|| whisper_hint(std::env::consts::OS, std::env::consts::ARCH))?;
    let model = model_path(env, data_dir, s).ok_or("Нет модели whisper: «Вид» → Компаньон → Разговор голосом → «Скачать распознавание»")?;
    if !model.is_file() {
        return Err(format!("Нет файла модели whisper: {}", model.display()));
    }
    // Звук живёт на диске только на время распознавания (Drop удаляет и при ошибке).
    let tmp = TempWav::named("stt");
    std::fs::write(&tmp.0, wav).map_err(|e| format!("Не записать звук во временный файл: {e}"))?;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let mut cmd = desk_claude::command::tokio_command(&bin);
    cmd.args(whisper_args(&model, &tmp.0, threads))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = bin.parent() {
        // Сборка релиза ищет библиотеки ggml рядом с собой.
        cmd.current_dir(dir);
    }
    let child = cmd.spawn().map_err(|e| format!("whisper.cpp не запустился ({}): {e}", bin.display()))?;
    let output = tokio::time::timeout(RECOGNIZE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| format!("whisper.cpp не ответил за {} с", RECOGNIZE_TIMEOUT.as_secs()))?
        .map_err(|e| format!("whisper.cpp: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
        return Err(format!("whisper.cpp завершился с ошибкой ({}): {}", output.status, last.chars().take(200).collect::<String>()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Тело `multipart/form-data` для `/audio/transcriptions` (без лишней зависимости).
pub fn multipart(boundary: &str, fields: &[(&str, &str)], wav: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(wav.len() + 512);
    for (k, v) in fields {
        b.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    b.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    b.extend(wav);
    b.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    b
}

async fn openai_recognize(env: &(dyn Env + Sync), http: &reqwest::Client, wav: &[u8]) -> Result<String, String> {
    let key = openai_key(env).ok_or_else(|| format!("Нет ключа {KEY_VAR} (или {}): задайте его в окружении или keys.env", voice::KEY_VAR))?;
    let url = format!("{}/audio/transcriptions", openai_url(env));
    let model = openai_model(env);
    let boundary = format!("slvs-{:016x}", rand::random::<u64>());
    let body = multipart(&boundary, &[("model", &model), ("language", "ru"), ("response_format", "json")], wav);
    let res = http
        .post(&url)
        .bearer_auth(&key)
        .header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .timeout(RECOGNIZE_TIMEOUT)
        .send()
        .await
        .map_err(|e| redact(&format!("Облачное распознавание ({}) недоступно: {e}", host_of(&url)), Some(&key)))?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|e| redact(&format!("Облачное распознавание: ответ оборвался: {e}"), Some(&key)))?;
    let v: Option<Value> = serde_json::from_slice(&bytes).ok();
    if !status.is_success() {
        let msg = v
            .as_ref()
            .and_then(|v| v.pointer("/error/message").or_else(|| v.get("error")).and_then(Value::as_str).map(String::from))
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).chars().take(200).collect());
        return Err(redact(&format!("Облачное распознавание ({}): HTTP {} — {}", host_of(&url), status.as_u16(), msg.chars().take(200).collect::<String>()), Some(&key)));
    }
    v.as_ref().and_then(|v| v.get("text")).and_then(Value::as_str).map(String::from).ok_or_else(|| "Облачное распознавание вернуло ответ без text".into())
}

// ---------- Состояние ----------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    pub running: bool,
    pub stage: String,
    pub error: Option<String>,
    pub done: Option<String>,
}

static INSTALL: Lazy<Mutex<InstallState>> = Lazy::new(|| Mutex::new(InstallState::default()));

fn install_state() -> InstallState {
    INSTALL.lock().map(|s| s.clone()).unwrap_or_default()
}

fn set_stage(stage: &str) {
    if let Ok(mut s) = INSTALL.lock() {
        s.stage = stage.into();
    }
}

/// Состояние движков для «Вид» (без ключей и без запуска программ).
pub fn status(env: &(dyn Env + Sync), data_dir: &Path) -> Value {
    let s = super::load(data_dir).stt;
    let bin = whisper_binary(env, data_dir);
    let models = whisper_models(data_dir);
    let model = model_path(env, data_dir, &s);
    let whisper_ready = bin.is_some() && model.as_ref().is_some_and(|m| m.is_file());
    let whisper_message = if bin.is_none() {
        whisper_hint(std::env::consts::OS, std::env::consts::ARCH)
    } else if !whisper_ready {
        "Нет модели whisper: нажмите «Скачать распознавание»".to_string()
    } else {
        String::new()
    };
    let key = openai_key(env).is_some();
    json!({
        "engine": s.engine,
        "model": s.model,
        "engines": {
            "whisper": {
                "ready": whisper_ready,
                "installed": bin.is_some(),
                "models": models,
                "model": model.and_then(|m| m.file_name().map(|n| n.to_string_lossy().into_owned())),
                "defaultModel": DEFAULT_MODEL,
                "downloadable": MODELS.iter().map(|(name, _, size)| json!({ "name": name, "mb": size / 1_000_000 })).collect::<Vec<_>>(),
                "message": whisper_message,
            },
            "openai": {
                "ready": key,
                "host": host_of(&openai_url(env)),
                "model": openai_model(env),
                "message": if key { String::new() } else { format!("Нет ключа {KEY_VAR} (или {}) в окружении или keys.env (адрес — {URL_VAR})", voice::KEY_VAR) },
            },
            "browser": { "ready": true, "message": "" },
        },
        "install": install_state(),
        "installTarget": asset_for(std::env::consts::OS, std::env::consts::ARCH).map(|a| a.name),
    })
}

// ---------- Установка ----------

pub use voice::Asset;

/// Сборка whisper.cpp под платформу (релиз b5907); `None` — готовой нет (macOS — brew).
pub fn asset_for(os: &str, arch: &str) -> Option<Asset> {
    let a = |name, sha256| Some(Asset { name, sha256 });
    match (os, arch) {
        ("linux", "x86_64") => a("whisper-bin-ubuntu-x64.tar.gz", "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd"),
        ("linux", "aarch64") => a("whisper-bin-ubuntu-arm64.tar.gz", "da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef"),
        ("windows", "x86_64") => a("whisper-bin-x64.zip", "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b"),
        _ => None,
    }
}

async fn download(http: &reqwest::Client, url: &str, sha: &str, max: u64) -> anyhow::Result<Vec<u8>> {
    if !(url.starts_with(WHISPER_RELEASE) || url.starts_with(MODELS_BASE)) {
        bail!("Адрес не из официальных релизов whisper.cpp: {url}");
    }
    let res = http.get(url).header("user-agent", "slvs-desk").timeout(Duration::from_secs(900)).send().await.with_context(|| format!("не скачать {url}"))?;
    if !res.status().is_success() {
        bail!("{url}: HTTP {}", res.status().as_u16());
    }
    let bytes = res.bytes().await.context("загрузка оборвалась")?;
    if bytes.len() as u64 > max {
        bail!("Файл больше {} МБ", max / 1_000_000);
    }
    let got = sha256_hex(&bytes);
    if got != sha {
        bail!("Контрольная сумма {url} не сходится: ждали {sha}, получили {got}");
    }
    Ok(bytes.to_vec())
}

/// Найти `name` в распакованном архиве (Windows — `Release/`, Linux — `whisper-bin-*/`).
fn find_file(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
    if let Some(e) = entries.iter().find(|e| e.file_name() == name && e.path().is_file()) {
        return Some(e.path());
    }
    if depth == 0 {
        return None;
    }
    entries.iter().filter(|e| e.path().is_dir()).find_map(|e| find_file(&e.path(), name, depth - 1))
}

/// Скачать whisper.cpp (если его нет) и модель `model` в `DATA_DIR/companion/stt/`.
pub async fn install(env: &(dyn Env + Sync), data_dir: &Path, http: &reqwest::Client, model: &str, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<String> {
    let (name, sha, size) = MODELS.iter().find(|(n, ..)| *n == model).copied().ok_or_else(|| anyhow!("Нет модели «{model}» для скачивания"))?;
    let r = root(data_dir);
    std::fs::create_dir_all(models_dir(data_dir)).with_context(|| format!("не создать {}", r.display()))?;
    let say = |m: &str| {
        set_stage(m);
        log(format!("Распознавание: {m}"));
    };

    // 1. Программа (своя в SLVS_WHISPER_BIN, из PATH или уже скачанная — не трогаем).
    if whisper_binary(env, data_dir).is_none() {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let asset = asset_for(os, arch).ok_or_else(|| anyhow!(whisper_hint(os, arch)))?;
        say(&format!("скачиваю {}", asset.name));
        let b = download(http, &format!("{WHISPER_RELEASE}{}", asset.name), asset.sha256, 64_000_000).await?;
        let staging = r.join(".staging");
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;
        let arc = staging.join(asset.name);
        std::fs::write(&arc, &b)?;
        say("распаковываю");
        let tar = PathBuf::from(desk_claude::command::tar_program());
        voice::run(&tar, &["-xf", &arc.to_string_lossy(), "-C", &staging.to_string_lossy()], &staging, Duration::from_secs(180)).await.context("Архив whisper.cpp не распаковался")?;
        let cli = find_file(&staging, &exe("whisper-cli"), 2).ok_or_else(|| anyhow!("В архиве нет {}", exe("whisper-cli")))?;
        let unpacked = cli.parent().map(Path::to_path_buf).unwrap_or_else(|| staging.clone());
        let target = r.join("whisper");
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&unpacked, &target).with_context(|| format!("не перенести в {}", target.display()))?;
        let _ = std::fs::remove_dir_all(&staging);
    }

    // 2. Модель.
    let file = format!("ggml-{name}.bin");
    let path = models_dir(data_dir).join(&file);
    let have = path.metadata().map(|m| m.len() == size).unwrap_or(false) && std::fs::read(&path).map(|b| sha256_hex(&b) == sha).unwrap_or(false);
    if !have {
        say(&format!("скачиваю модель {file} (≈{} МБ)", size / 1_000_000));
        let b = download(http, &format!("{MODELS_BASE}{file}"), sha, size + 1).await?;
        crate::util::write_atomic(&path, &b)?;
    }
    let done = format!("whisper.cpp готов: модель {file}");
    log(format!("Распознавание: {done}"));
    Ok(done)
}

// ---------- Маршруты ----------

/// `GET /api/companion/stt` — настройки и состояние движков.
pub async fn route_get(State(desk): State<AppState>) -> Json<Value> {
    Json(status(&*desk.env, &desk.paths.data_dir))
}

#[derive(Deserialize)]
pub struct Patch {
    engine: Option<String>,
    model: Option<String>,
}

/// `POST /api/companion/stt` — `{ engine, model }`.
pub async fn route_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let p: Patch = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let dd = &desk.paths.data_dir;
    let mut s = super::load(dd);
    if let Some(e) = p.engine {
        if !ENGINES.contains(&e.as_str()) {
            return Err(ApiError::new(400, format!("Нет движка «{e}»")));
        }
        s.stt.engine = e;
    }
    if let Some(m) = p.model {
        s.stt.model = m;
    }
    s.stt = normalize(s.stt);
    super::save(dd, &s).map_err(|e| ApiError::new(500, format!("Настройки распознавания не записаны: {e}")))?;
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(status(&*desk.env, dd)))
}

/// `POST /api/companion/stt/recognize` — тело `audio/wav` → `{ text, engine, ms }`; ошибка — `{ error }`.
pub async fn route_recognize(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    if bytes.len() > MAX_AUDIO {
        return Err(ApiError::new(413, format!("Звук больше {} МБ", MAX_AUDIO / 1024 / 1024)));
    }
    let dd = &desk.paths.data_dir;
    let s = normalize(super::load(dd).stt);
    let started = Instant::now();
    let text = recognize(&*desk.env, dd, &desk.http, &s, &bytes).await.map_err(|e| ApiError::new(502, e))?;
    Ok(Json(json!({ "text": text, "engine": s.engine, "ms": started.elapsed().as_millis() as u64 })))
}

#[derive(Deserialize, Default)]
pub struct InstallBody {
    model: Option<String>,
}

/// `POST /api/companion/stt/install` — `{ model? }`: скачать whisper.cpp и модель в фоне.
pub async fn route_install(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let b: InstallBody = if bytes.is_empty() { InstallBody::default() } else { serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))? };
    let model = b.model.unwrap_or_else(|| DEFAULT_MODEL.into());
    if !MODELS.iter().any(|(n, ..)| *n == model) {
        return Err(ApiError::new(400, format!("Нет модели «{model}» для скачивания")));
    }
    {
        let mut st = INSTALL.lock().map_err(|_| ApiError::new(500, "состояние установки"))?;
        if st.running {
            return Err(ApiError::new(409, "Распознавание уже скачивается"));
        }
        *st = InstallState { running: true, stage: "начинаю".into(), ..Default::default() };
    }
    let d = desk.clone();
    tokio::spawn(async move {
        let res = install(&*d.env, &d.paths.data_dir, &d.http, &model, &|line| tracing::info!("{line}")).await;
        if let Ok(mut st) = INSTALL.lock() {
            st.running = false;
            st.stage.clear();
            match res {
                Ok(m) => st.done = Some(m),
                Err(e) => {
                    tracing::warn!("распознавание: установка не удалась: {e:#}");
                    st.error = Some(format!("{e:#}"));
                }
            }
        }
        d.bus.emit(DeskEvent::CompanionChanged);
    });
    Ok(Json(status(&*desk.env, &desk.paths.data_dir)))
}

#[cfg(test)]
#[path = "stt_tests.rs"]
mod tests;
