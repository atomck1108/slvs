//! Голос компаньона: реплики `[say: …]` озвучивает сервер, панель играет WAV через Web Audio
//! (рот аватара — по громкости звука). Включает голос владелец сам, на каждом устройстве
//! (по умолчанию выключен, `web/src/companion/voice.ts`); здесь — только движки и их настройки.
//!
//! Движки:
//! - `piper` (по умолчанию) — локальный Piper (`DATA_DIR/companion/voice/`): программа
//!   `piper/piper[.exe]` (релиз rhasspy/piper 2023.11.14-2, MIT) или `venv/bin/piper` (pip
//!   `piper-tts`, на macOS: в архиве релиза для macOS нет библиотек) и голоса `voices/*.onnx`
//!   (по умолчанию `ru_RU-irina-medium`, женский); своя программа — `SLVS_PIPER_BIN`. Текст — через stdin в UTF-8, WAV — во
//!   временный файл. Скачивает [`install`]: кнопка в «Вид», `slvs --install-voice` в установщиках.
//! - `openai` — любой OpenAI-совместимый `/v1/audio/speech`: адрес `SLVS_TTS_BASE_URL`
//!   (по умолчанию api.openai.com), ключ `SLVS_TTS_API_KEY`, модель `SLVS_TTS_MODEL` — из окружения
//!   или `keys.env` CLIProxy. Ключ не покидает сервер: ни в ответах API, ни в журнале.
//! - `browser` — Web Speech API самой страницы (сервер не участвует; в WebKitGTK его нет).
//!
//! В журнал не пишем ни текст реплик, ни ключи — только длину и время синтеза.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::app::{ApiError, AppState};
use crate::config::Env;
use crate::types::DeskEvent;

pub const ENGINES: [&str; 3] = ["piper", "openai", "browser"];
/// Самая длинная реплика для синтеза (как `SAY_MAX` у тега `[say]`, с запасом на «Проверить голос»).
pub const MAX_TEXT: usize = 600;
pub const RATE_MIN: f32 = 0.5;
pub const RATE_MAX: f32 = 2.0;
/// Голос Piper по умолчанию (женский русский).
pub const DEFAULT_PIPER_VOICE: &str = "ru_RU-irina-medium";
/// Голоса OpenAI `/v1/audio/speech`; по умолчанию — женский «nova».
pub const OPENAI_VOICES: [&str; 11] = ["nova", "shimmer", "coral", "sage", "alloy", "ash", "ballad", "echo", "fable", "onyx", "verse"];
const OPENAI_DEFAULT_URL: &str = "https://api.openai.com/v1";
const OPENAI_DEFAULT_MODEL: &str = "gpt-4o-mini-tts";
pub const KEY_VAR: &str = "SLVS_TTS_API_KEY";
pub const URL_VAR: &str = "SLVS_TTS_BASE_URL";
pub const MODEL_VAR: &str = "SLVS_TTS_MODEL";
/// Своя программа Piper вместо скачанной.
pub const PIPER_BIN_VAR: &str = "SLVS_PIPER_BIN";
const SYNTH_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_AUDIO: usize = 32 * 1024 * 1024;

/// Настройки голоса, общие для устройств (вкл/выкл и громкость — на устройстве, в браузере).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceSettings {
    pub engine: String,
    /// Голос движка (пусто — по умолчанию).
    pub voice: String,
    /// Скорость речи 0.5–2.
    pub rate: f32,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        VoiceSettings { engine: "piper".into(), voice: String::new(), rate: 1.0 }
    }
}

impl VoiceSettings {
    pub fn is_default(&self) -> bool {
        *self == VoiceSettings::default()
    }
}

pub fn root(data_dir: &Path) -> PathBuf {
    super::dir(data_dir).join("voice")
}

fn voices_dir(data_dir: &Path) -> PathBuf {
    root(data_dir).join("voices")
}

pub(super) fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    }
}

/// Программа Piper: `SLVS_PIPER_BIN`, скачанная или из venv. `piper` из `PATH` не берём: на Linux
/// так называется и настройка игровых мышей (libratbag).
pub fn piper_binary(env: &(dyn Env + Sync), data_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = env.var(PIPER_BIN_VAR).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let r = root(data_dir);
    let venv = if cfg!(windows) { r.join("venv").join("Scripts").join("piper.exe") } else { r.join("venv").join("bin").join("piper") };
    [r.join("piper").join(exe("piper")), venv].into_iter().find(|p| p.is_file())
}

/// Установленные голоса Piper (`voices/<имя>.onnx` с `<имя>.onnx.json` рядом).
pub fn piper_voices(data_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(voices_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".onnx")?.to_string();
            e.path().with_extension("onnx.json").is_file().then_some(stem)
        })
        .collect();
    out.sort();
    out
}

/// Ключ облачного движка (только сервер).
fn openai_key(env: &(dyn Env + Sync)) -> Option<String> {
    crate::cliproxy::env_or_keys(env, KEY_VAR)
}

fn openai_url(env: &(dyn Env + Sync)) -> String {
    crate::cliproxy::env_or_keys(env, URL_VAR).unwrap_or_else(|| OPENAI_DEFAULT_URL.into()).trim_end_matches('/').to_string()
}

/// Адрес для показа: только схема и хост (в пути и запросе бывают токены).
pub fn host_of(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default();
    if scheme.is_empty() {
        host.into()
    } else {
        format!("{scheme}://{host}")
    }
}

/// Убрать ключ из текста (ответ стороннего сервиса может его повторить).
pub fn redact(text: &str, secret: Option<&str>) -> String {
    match secret.filter(|s| s.len() >= 4) {
        Some(s) => text.replace(s, "***"),
        None => text.into(),
    }
}

/// Привести настройки к допустимым: движок из списка, скорость в пределах.
pub fn normalize(mut s: VoiceSettings) -> VoiceSettings {
    if !ENGINES.contains(&s.engine.as_str()) {
        s.engine = VoiceSettings::default().engine;
    }
    if !s.rate.is_finite() {
        s.rate = 1.0;
    }
    s.rate = s.rate.clamp(RATE_MIN, RATE_MAX);
    s.voice = s.voice.trim().chars().take(80).collect();
    s
}

/// Текст для синтеза: одна строка (Piper читает построчно), без пустоты.
pub fn speech_text(text: &str) -> Result<String, String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err("Пустая реплика".into());
    }
    if t.chars().count() > MAX_TEXT {
        return Err(format!("Реплика длиннее {MAX_TEXT} символов"));
    }
    Ok(t)
}

/// WAV ли это (RIFF…WAVE).
pub fn is_wav(b: &[u8]) -> bool {
    b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WAVE"
}

// ---------- Состояние установки ----------

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallState {
    pub running: bool,
    /// Что делается сейчас (для полосы хода).
    pub stage: String,
    pub error: Option<String>,
    /// Чем кончилась последняя установка.
    pub done: Option<String>,
}

static INSTALL: Lazy<Mutex<InstallState>> = Lazy::new(|| Mutex::new(InstallState::default()));
/// Синтез по одному: Piper загружает модель на каждый вызов и занимает все ядра.
static SYNTH: Lazy<tokio::sync::Semaphore> = Lazy::new(|| tokio::sync::Semaphore::new(1));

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
    let s = super::load(data_dir).voice;
    let bin = piper_binary(env, data_dir);
    let voices = piper_voices(data_dir);
    let piper_ready = bin.is_some() && !voices.is_empty();
    let piper_message = match (&bin, voices.is_empty()) {
        (None, _) => "Piper не установлен: нажмите «Скачать голос» (≈90 МБ)".to_string(),
        (Some(_), true) => format!("Нет голоса Piper в {}: нажмите «Скачать голос»", voices_dir(data_dir).display()),
        _ => String::new(),
    };
    let key = openai_key(env).is_some();
    json!({
        "engine": s.engine,
        "voice": s.voice,
        "rate": s.rate,
        "engines": {
            "piper": {
                "ready": piper_ready,
                "installed": bin.is_some(),
                "voices": voices,
                "defaultVoice": DEFAULT_PIPER_VOICE,
                "message": piper_message,
            },
            "openai": {
                "ready": key,
                "voices": OPENAI_VOICES,
                "defaultVoice": OPENAI_VOICES[0],
                "host": host_of(&openai_url(env)),
                "model": crate::cliproxy::env_or_keys(env, MODEL_VAR).unwrap_or_else(|| OPENAI_DEFAULT_MODEL.into()),
                "message": if key { String::new() } else { format!("Нет ключа {KEY_VAR} в окружении или keys.env (адрес — {URL_VAR})") },
            },
            "browser": { "ready": true, "voices": [], "message": "" },
        },
        "install": install_state(),
        "installTarget": asset_for(std::env::consts::OS, std::env::consts::ARCH).map(|a| a.name),
    })
}

// ---------- Синтез ----------

/// Озвучить текст движком `s` (кроме `browser`): WAV.
pub async fn synthesize(env: &(dyn Env + Sync), data_dir: &Path, http: &reqwest::Client, s: &VoiceSettings, text: &str) -> Result<Vec<u8>, String> {
    let text = speech_text(text)?;
    let _turn = SYNTH.acquire().await.map_err(|_| "Голос занят".to_string())?;
    let started = Instant::now();
    let res = match s.engine.as_str() {
        "piper" => piper_say(env, data_dir, s, &text).await,
        "openai" => openai_say(env, http, s, &text).await,
        "browser" => Err("Движок «Браузер» говорит в самой странице, сервер его не озвучивает".into()),
        other => Err(format!("Нет движка «{other}»")),
    };
    match &res {
        Ok(wav) => tracing::info!("голос {}: {} симв. → {} КБ за {} мс", s.engine, text.chars().count(), wav.len() / 1024, started.elapsed().as_millis()),
        Err(e) => tracing::warn!("голос {}: {e}", s.engine),
    }
    res
}

/// Аргументы Piper: и релиз C++, и `piper-tts` понимают `-m`, `-f` и `--length_scale`.
pub fn piper_args(model: &Path, out: &Path, rate: f32) -> Vec<String> {
    let length = 1.0 / rate.clamp(RATE_MIN, RATE_MAX);
    vec!["-m".into(), model.to_string_lossy().into_owned(), "-f".into(), out.to_string_lossy().into_owned(), "--length_scale".into(), format!("{length:.3}")]
}

/// Временный WAV (синтез Piper, распознавание whisper.cpp): удаляется при выходе из вызова.
pub(super) struct TempWav(pub(super) PathBuf);

impl TempWav {
    fn new() -> TempWav {
        TempWav::named("say")
    }

    pub(super) fn named(kind: &str) -> TempWav {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        TempWav(std::env::temp_dir().join(format!("slvs-{kind}-{}-{n}.wav", std::process::id())))
    }
}

impl Drop for TempWav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn piper_say(env: &(dyn Env + Sync), data_dir: &Path, s: &VoiceSettings, text: &str) -> Result<Vec<u8>, String> {
    let bin = piper_binary(env, data_dir).ok_or("Piper не установлен: «Вид» → Голос → «Скачать голос»")?;
    let voices = piper_voices(data_dir);
    let voice = if voices.contains(&s.voice) {
        s.voice.clone()
    } else if voices.iter().any(|v| v == DEFAULT_PIPER_VOICE) {
        DEFAULT_PIPER_VOICE.into()
    } else {
        voices.first().cloned().ok_or("Нет голоса Piper: «Вид» → Голос → «Скачать голос»")?
    };
    let model = voices_dir(data_dir).join(format!("{voice}.onnx"));
    let tmp = TempWav::new();
    let out = tmp.0.clone();
    let mut cmd = desk_claude::command::tokio_command(&bin);
    cmd.args(piper_args(&model, &out, s.rate))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = bin.parent() {
        // Релиз C++ ищет espeak-ng-data и библиотеки рядом с собой.
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Piper не запустился ({}): {e}", bin.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt as _;
        let line = format!("{text}\n");
        stdin.write_all(line.as_bytes()).await.map_err(|e| format!("Piper не принял текст: {e}"))?;
    }
    let out_res = tokio::time::timeout(SYNTH_TIMEOUT, child.wait_with_output()).await.map_err(|_| format!("Piper не ответил за {} с", SYNTH_TIMEOUT.as_secs()))?;
    let output = out_res.map_err(|e| format!("Piper: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        // Последняя строка без текста реплики (Piper её не печатает, но на всякий случай режем).
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().replace(text, "…");
        return Err(format!("Piper завершился с ошибкой ({}): {}", output.status, last.chars().take(200).collect::<String>()));
    }
    let wav = std::fs::read(&out).map_err(|e| format!("Piper не записал звук: {e}"))?;
    if !is_wav(&wav) {
        return Err("Piper вернул не WAV".into());
    }
    Ok(wav)
}

async fn openai_say(env: &(dyn Env + Sync), http: &reqwest::Client, s: &VoiceSettings, text: &str) -> Result<Vec<u8>, String> {
    let key = openai_key(env).ok_or_else(|| format!("Нет ключа {KEY_VAR}: задайте его в окружении или keys.env"))?;
    let url = format!("{}/audio/speech", openai_url(env));
    let model = crate::cliproxy::env_or_keys(env, MODEL_VAR).unwrap_or_else(|| OPENAI_DEFAULT_MODEL.into());
    let voice = if s.voice.is_empty() { OPENAI_VOICES[0].to_string() } else { s.voice.clone() };
    let body = json!({ "model": model, "input": text, "voice": voice, "response_format": "wav", "speed": s.rate });
    let res = http
        .post(&url)
        .bearer_auth(&key)
        .json(&body)
        .timeout(SYNTH_TIMEOUT)
        .send()
        .await
        .map_err(|e| redact(&format!("Облачный голос ({}) недоступен: {e}", host_of(&url)), Some(&key)))?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|e| redact(&format!("Облачный голос: ответ оборвался: {e}"), Some(&key)))?;
    if !status.is_success() {
        let text_body = String::from_utf8_lossy(&bytes);
        let msg = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.pointer("/error/message").or_else(|| v.get("error")).and_then(Value::as_str).map(String::from))
            .unwrap_or_else(|| text_body.chars().take(200).collect());
        return Err(redact(&format!("Облачный голос ({}): HTTP {} — {}", host_of(&url), status.as_u16(), msg.chars().take(200).collect::<String>()), Some(&key)));
    }
    if bytes.len() > MAX_AUDIO {
        return Err("Облачный голос: слишком длинный звук".into());
    }
    if !is_wav(&bytes) {
        return Err("Облачный голос вернул не WAV (нужен response_format=wav)".into());
    }
    Ok(bytes.to_vec())
}

// ---------- Установка Piper ----------

/// Архив Piper под платформу.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: &'static str,
    pub sha256: &'static str,
}

const PIPER_RELEASE: &str = "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/";
const VOICES_BASE: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/ru/ru_RU/irina/medium/";
const VOICE_FILES: [(&str, &str); 2] = [
    ("ru_RU-irina-medium.onnx", "8ff38212d23da300bbe3705c645e6e5b9475f0bfde01558eb17813e22acaaaaa"),
    ("ru_RU-irina-medium.onnx.json", "c2ec28bb38e2b59e93b959b3e40348c1afebbd272f30fed5d41205d08e98a9d7"),
];
/// Версия `piper-tts` для macOS (venv): в архиве релиза 2023 для macOS нет библиотек.
const PIPER_PY: &str = "piper-tts==1.3.0";

/// Архив релиза под ОС и архитектуру; `None` — готового нет (macOS — через `piper-tts` в venv).
pub fn asset_for(os: &str, arch: &str) -> Option<Asset> {
    let a = |name, sha256| Some(Asset { name, sha256 });
    match (os, arch) {
        ("linux", "x86_64") => a("piper_linux_x86_64.tar.gz", "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992"),
        ("linux", "aarch64") => a("piper_linux_aarch64.tar.gz", "fea0fd2d87c54dbc7078d0f878289f404bd4d6eea6e7444a77835d1537ab88eb"),
        ("windows", "x86_64") => a("piper_windows_amd64.zip", "f3c58906402b24f3a96d92145f58acba6d86c9b5db896d207f78dc80811efcea"),
        _ => None,
    }
}

pub(super) fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

async fn download(http: &reqwest::Client, url: &str, max: usize) -> anyhow::Result<Vec<u8>> {
    if !(url.starts_with(PIPER_RELEASE) || url.starts_with(VOICES_BASE)) {
        bail!("Адрес не из официальных релизов Piper: {url}");
    }
    let res = http.get(url).header("user-agent", "slvs-desk").timeout(Duration::from_secs(600)).send().await.with_context(|| format!("не скачать {url}"))?;
    if !res.status().is_success() {
        bail!("{url}: HTTP {}", res.status().as_u16());
    }
    let bytes = res.bytes().await.context("загрузка оборвалась")?;
    if bytes.len() > max {
        bail!("Файл больше {} МБ", max / 1024 / 1024);
    }
    Ok(bytes.to_vec())
}

async fn fetch_checked(http: &reqwest::Client, url: &str, sha: &str) -> anyhow::Result<Vec<u8>> {
    let b = download(http, url, 200 * 1024 * 1024).await?;
    let got = sha256_hex(&b);
    if got != sha {
        bail!("Контрольная сумма {url} не сходится: ждали {sha}, получили {got}");
    }
    Ok(b)
}

pub(super) async fn run(program: &Path, args: &[&str], cwd: &Path, timeout: Duration) -> anyhow::Result<()> {
    let mut cmd = desk_claude::command::tokio_command(program);
    cmd.args(args).current_dir(cwd).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output()).await.map_err(|_| anyhow!("{} не уложился в {} с", program.display(), timeout.as_secs()))??;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
        bail!("{} {}: {}", program.display(), out.status, last.chars().take(300).collect::<String>());
    }
    Ok(())
}

/// Скачать Piper и женский русский голос в `DATA_DIR/companion/voice/`, проверить пробной фразой.
/// `log` — строки хода (установщики печатают их, панель показывает этап).
pub async fn install(env: &(dyn Env + Sync), data_dir: &Path, http: &reqwest::Client, log: &(dyn Fn(String) + Sync)) -> anyhow::Result<String> {
    let r = root(data_dir);
    std::fs::create_dir_all(voices_dir(data_dir)).with_context(|| format!("не создать {}", r.display()))?;
    let say = |m: &str| {
        set_stage(m);
        log(format!("Голос: {m}"));
    };

    // 1. Голос (≈63 МБ).
    for (name, sha) in VOICE_FILES {
        let path = voices_dir(data_dir).join(name);
        if path.is_file() && std::fs::read(&path).map(|b| sha256_hex(&b) == sha).unwrap_or(false) {
            continue;
        }
        say(&format!("скачиваю {name}"));
        let b = fetch_checked(http, &format!("{VOICES_BASE}{name}"), sha).await?;
        crate::util::write_atomic(&path, &b)?;
    }

    // 2. Программа (своя в SLVS_PIPER_BIN или уже скачанная — не трогаем).
    let os = std::env::consts::OS;
    let have = piper_binary(env, data_dir);
    if have.is_none() {
        match asset_for(os, std::env::consts::ARCH) {
            Some(asset) => {
                say(&format!("скачиваю {}", asset.name));
                let b = fetch_checked(http, &format!("{PIPER_RELEASE}{}", asset.name), asset.sha256).await?;
                let staging = r.join(".staging");
                let _ = std::fs::remove_dir_all(&staging);
                std::fs::create_dir_all(&staging)?;
                let arc = staging.join(asset.name);
                std::fs::write(&arc, &b)?;
                say("распаковываю");
                let tar = PathBuf::from(desk_claude::command::tar_program());
                run(&tar, &["-xf", &arc.to_string_lossy(), "-C", &staging.to_string_lossy()], &staging, Duration::from_secs(180)).await.context("Архив Piper не распаковался")?;
                let unpacked = staging.join("piper");
                if !unpacked.join(exe("piper")).is_file() {
                    bail!("В архиве нет piper/{}", exe("piper"));
                }
                let target = r.join("piper");
                let _ = std::fs::remove_dir_all(&target);
                std::fs::rename(&unpacked, &target).with_context(|| format!("не перенести в {}", target.display()))?;
                let _ = std::fs::remove_dir_all(&staging);
            }
            None if os == "macos" || os == "linux" => {
                // macOS: в архиве релиза нет библиотек — `piper-tts` из PyPI в отдельном venv.
                say(&format!("ставлю {PIPER_PY} в venv (Python 3)"));
                let python = desk_claude::command::which(std::ffi::OsStr::new("python3")).ok_or_else(|| anyhow!("Нет python3: поставьте Xcode Command Line Tools (xcode-select --install) и повторите"))?;
                let venv = r.join("venv");
                run(&python, &["-m", "venv", &venv.to_string_lossy()], &r, Duration::from_secs(180)).await.context("venv не создался")?;
                let pip = venv.join("bin").join("pip");
                run(&pip, &["install", "--disable-pip-version-check", "-q", PIPER_PY], &r, Duration::from_secs(900)).await.context("piper-tts не поставился")?;
            }
            None => bail!("Готового Piper для {os}/{} нет: поставьте piper сами и укажите путь в {PIPER_BIN_VAR}", std::env::consts::ARCH),
        }
    }

    // 3. Пробная фраза.
    say("проверяю пробной фразой");
    let wav = piper_say(env, data_dir, &VoiceSettings::default(), "Проверка голоса.").await.map_err(|e| anyhow!(e))?;
    let done = format!("Piper готов: голос {DEFAULT_PIPER_VOICE}, пробная фраза {} КБ", wav.len() / 1024);
    log(format!("Голос: {done}"));
    Ok(done)
}

// ---------- Маршруты ----------

/// `GET /api/companion/voice` — настройки и состояние движков.
pub async fn route_get(State(desk): State<AppState>) -> Json<Value> {
    Json(status(&*desk.env, &desk.paths.data_dir))
}

#[derive(Deserialize)]
pub struct Patch {
    engine: Option<String>,
    voice: Option<String>,
    rate: Option<f32>,
}

/// `POST /api/companion/voice` — `{ engine, voice, rate }`.
pub async fn route_post(State(desk): State<AppState>, bytes: Bytes) -> Result<Json<Value>, ApiError> {
    let p: Patch = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let dd = &desk.paths.data_dir;
    let mut s = super::load(dd);
    if let Some(e) = p.engine {
        if !ENGINES.contains(&e.as_str()) {
            return Err(ApiError::new(400, format!("Нет движка «{e}»")));
        }
        if e != s.voice.engine {
            s.voice.voice.clear();
        }
        s.voice.engine = e;
    }
    if let Some(v) = p.voice {
        s.voice.voice = v;
    }
    if let Some(r) = p.rate {
        s.voice.rate = r;
    }
    s.voice = normalize(s.voice);
    super::save(dd, &s).map_err(|e| ApiError::new(500, format!("Настройки голоса не записаны: {e}")))?;
    desk.bus.emit(DeskEvent::CompanionChanged);
    Ok(Json(status(&*desk.env, dd)))
}

#[derive(Deserialize)]
pub struct SayBody {
    text: String,
    /// Для «Проверить голос» до сохранения: движок, голос и скорость из формы.
    engine: Option<String>,
    voice: Option<String>,
    rate: Option<f32>,
}

/// `POST /api/companion/voice/say` — `{ text }` → `audio/wav`; ошибка — JSON `{ error }`.
pub async fn route_say(State(desk): State<AppState>, bytes: Bytes) -> Result<Response, ApiError> {
    let b: SayBody = serde_json::from_slice(&bytes).map_err(|e| ApiError::new(400, format!("Некорректный JSON: {e}")))?;
    let dd = &desk.paths.data_dir;
    let mut s = super::load(dd).voice;
    if let Some(e) = b.engine {
        if e != s.engine {
            s.voice.clear();
        }
        s.engine = e;
    }
    if let Some(v) = b.voice {
        s.voice = v;
    }
    if let Some(r) = b.rate {
        s.rate = r;
    }
    if !ENGINES.contains(&s.engine.as_str()) {
        return Err(ApiError::new(400, format!("Нет движка «{}»", s.engine)));
    }
    let s = normalize(s);
    let wav = synthesize(&*desk.env, dd, &desk.http, &s, &b.text).await.map_err(|e| ApiError::new(502, e))?;
    Ok(([(header::CONTENT_TYPE, "audio/wav"), (header::CACHE_CONTROL, "no-store")], wav).into_response())
}

/// `POST /api/companion/voice/install` — скачать Piper и голос в фоне (ход — в `GET …/voice`).
pub async fn route_install(State(desk): State<AppState>) -> Result<Json<Value>, ApiError> {
    {
        let mut st = INSTALL.lock().map_err(|_| ApiError::new(500, "состояние установки"))?;
        if st.running {
            return Err(ApiError::new(409, "Голос уже скачивается"));
        }
        *st = InstallState { running: true, stage: "начинаю".into(), ..Default::default() };
    }
    let d = desk.clone();
    tokio::spawn(async move {
        let res = install(&*d.env, &d.paths.data_dir, &d.http, &|line| tracing::info!("{line}")).await;
        if let Ok(mut st) = INSTALL.lock() {
            st.running = false;
            st.stage.clear();
            match res {
                Ok(m) => st.done = Some(m),
                Err(e) => {
                    tracing::warn!("голос: установка не удалась: {e:#}");
                    st.error = Some(format!("{e:#}"));
                }
            }
        }
        d.bus.emit(DeskEvent::CompanionChanged);
    });
    Ok(Json(status(&*desk.env, &desk.paths.data_dir)))
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
