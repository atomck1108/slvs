//! Центр проблем: что в окружении сломалось и как это починить — одним запросом для индикатора в шапке.
//!
//! Источники — существующие проверки, без копий логики: мастер программ (`tools_setup::status`: нет
//! Claude Code или Git, нет входа, CLIProxy не отвечает), остановка Claude по лимиту (`claude_stop`),
//! паузы запасных моделей (`failover`), место на диске (`disk::space`), новая версия (`update`).
//! Сервер отдаёт виды и данные, тексты и кнопки — у веба (`problemsText.ts`).
//!
//! * `GET /api/problems` — список.
//! * `GET /api/problems/report` — то же для отчёта: версия, ОС, сборка, хвост журнала; всё через
//!   [`redact::Redactor`]. Отчёт никуда не уходит: веб открывает страницу нового issue зеркала.
//! * `GET /api/problems/about` — версия, система и сборка для «Настройки → О программе».

pub mod redact;
#[cfg(test)]
mod tests;

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::app::AppState;
use crate::cliproxy_admin::core::Ctx;
use crate::tools_setup;

/// Строк журнала в отчёте.
pub const LOG_LINES: usize = 200;
/// С конца файла журнала читается не больше (байт).
const LOG_TAIL_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warn,
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Problem {
    /// Нет обязательной программы (Git, Claude Code).
    ToolMissing { key: String, label: String, hint: String, installable: bool },
    /// Мастер ставит недостающее.
    Installing { last: Option<String> },
    /// Claude Code есть, но не вошёл (и нет CLIProxy, ключа API).
    Login,
    /// CLIProxyAPI установлен, но не отвечает.
    CliproxyDown,
    /// Лимит: Claude остановлен (`route` = `claude`) или маршрут/модель на паузе до `until`.
    Limit { route: String, until: Option<String>, fallback: Option<String>, reason: Option<String> },
    DiskLow { free: Option<u64>, min_free: u64 },
    /// Вышла новая версия — сведение, не ошибка.
    Update { current: String, latest: String },
}

impl Problem {
    pub fn level(&self) -> Level {
        match self {
            Problem::ToolMissing { .. } => Level::Error,
            Problem::Installing { .. } | Problem::Update { .. } => Level::Info,
            Problem::Login | Problem::CliproxyDown | Problem::Limit { .. } | Problem::DiskLow { .. } => Level::Warn,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// Устойчивый ключ пункта (`tool:git`, `limit:model:x`).
    pub id: String,
    pub level: Level,
    #[serde(flatten)]
    pub problem: Problem,
}

/// Остановка Claude по лимиту (`claude_stop`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stopped {
    pub until: Option<String>,
    pub fallback: Option<String>,
}

/// Сессия не на своей модели (`failover`): своя модель → на чём работает сейчас.
#[derive(Debug, Clone, PartialEq)]
pub struct Fallback {
    pub preferred: Option<String>,
    pub current: Option<String>,
}

/// Снимок проверок; [`build`] делает из него список.
#[derive(Debug, Clone)]
pub struct Inputs {
    pub setup: Option<tools_setup::Status>,
    pub stopped: Option<Stopped>,
    /// Паузы `failover`: маршрут (`claude`, `cursor`, `bothub`, `other`) или `model:<id>`.
    pub cooldowns: Vec<(String, crate::failover::Cooldown)>,
    pub fallbacks: Vec<Fallback>,
    pub disk: Option<crate::disk::Space>,
    /// Новая версия: (текущая, последняя).
    pub update: Option<(String, String)>,
    pub now: DateTime<Utc>,
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.with_timezone(&Utc))
}

/// На чём работают сессии, чья своя модель на паузе `key`.
fn fallback_for(key: &str, fallbacks: &[Fallback]) -> Option<String> {
    fallbacks
        .iter()
        .filter(|f| match key.strip_prefix("model:") {
            Some(id) => f.preferred.as_deref() == Some(id),
            None => crate::provider_health::route_key(f.preferred.as_deref()) == key,
        })
        .find_map(|f| f.current.clone())
}

pub fn build(i: &Inputs) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut push = |id: String, p: Problem| out.push(Item { id, level: p.level(), problem: p });
    if let Some(s) = &i.setup {
        if s.run.running {
            push("installing".into(), Problem::Installing { last: s.run.lines.last().cloned() });
        } else {
            for t in s.tools.iter().filter(|t| !t.found && !t.optional) {
                push(format!("tool:{}", t.key), Problem::ToolMissing { key: t.key.into(), label: t.label.into(), hint: t.hint.clone(), installable: t.installable });
            }
        }
        if s.login.is_some() {
            push("login".into(), Problem::Login);
        }
        if s.tools.iter().any(|t| t.key == "cliproxy" && t.found) && !s.proxy_running {
            push("cliproxy".into(), Problem::CliproxyDown);
        }
    }
    if let Some(st) = &i.stopped {
        push("limit:claude".into(), Problem::Limit { route: "claude".into(), until: st.until.clone(), fallback: st.fallback.clone(), reason: None });
    }
    for (key, c) in &i.cooldowns {
        if !parse_time(&c.until).is_some_and(|u| u > i.now) || (key == "claude" && i.stopped.is_some()) {
            continue;
        }
        let route = key.clone();
        push(format!("limit:{key}"), Problem::Limit { fallback: fallback_for(key, &i.fallbacks), route, until: Some(c.until.clone()), reason: Some(c.reason.clone()).filter(|r| !r.is_empty()) });
    }
    if let Some(d) = i.disk.filter(|d| d.low) {
        push("disk".into(), Problem::DiskLow { free: d.free, min_free: d.min_free });
    }
    if let Some((current, latest)) = &i.update {
        push("update".into(), Problem::Update { current: current.clone(), latest: latest.clone() });
    }
    // Ошибки первыми, сведения последними; внутри — как собраны.
    out.sort_by_key(|it| it.level as u8);
    out
}

/// Опросить существующие проверки (параллельно).
pub async fn collect(desk: &crate::Desk) -> Inputs {
    let ctx = Ctx::from_desk(desk);
    let stop = async {
        let info = desk.limits.get(desk.env.clone(), false).await.ok();
        desk.claude_stop.status(info.as_ref(), Utc::now()).await
    };
    let (setup, stop, disk, update) = tokio::join!(tools_setup::status(&ctx, desk.config().lang), stop, crate::disk::space(desk), desk.updater.status());
    let fo = desk.failover.snapshot();
    Inputs {
        setup: Some(setup),
        stopped: stop.stopped.then(|| Stopped { until: stop.until.clone(), fallback: stop.fallback_model.clone() }),
        cooldowns: fo.cooldowns.into_iter().collect(),
        fallbacks: fo.switched.into_iter().map(|s| Fallback { preferred: s.preferred, current: s.current }).collect(),
        disk: Some(disk),
        update: update.check.available.then(|| (update.check.current.clone(), update.check.latest.clone())),
        now: Utc::now(),
    }
}

// ---------- журнал ----------

/// Последний журнал сервера: `DATA_DIR/logs/desk-<дата>.log` с самой поздней датой.
pub fn latest_log(logs: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("desk-") && n.ends_with(".log")))
        .collect();
    files.sort();
    files.pop()
}

/// Последние `n` строк текста.
pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn read_tail(path: &Path, n: usize) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(LOG_TAIL_BYTES);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    // Первая строка после середины файла — обрезок.
    let text = if start > 0 { text.split_once('\n').map(|(_, r)| r).unwrap_or("") } else { &text };
    Ok(tail_lines(text, n))
}

// ---------- HTTP ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProblemsBody {
    items: Vec<Item>,
}

/// `GET /api/problems`.
async fn list_route(State(desk): State<AppState>) -> Response {
    Json(ProblemsBody { items: build(&collect(&desk).await) }).into_response()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    /// Зеркало для issue (`owner/repo`, как у обновления готовых сборок); `None` — сборка без него.
    repo: Option<String>,
    version: String,
    os: &'static str,
    arch: &'static str,
    /// Как поставлено приложение (`update::InstallKind`).
    build: &'static str,
    /// Пункты центра проблем, очищенные.
    items: serde_json::Value,
    /// Хвост журнала, очищенный.
    log: String,
}

/// `GET /api/problems/report` — данные для «Сообщить о проблеме», уже без личных данных.
async fn report_route(State(desk): State<AppState>) -> Response {
    let items = build(&collect(&desk).await);
    let r = redact::Redactor::from_desk(&desk);
    let mut items = serde_json::to_value(items).unwrap_or_default();
    r.redact_json(&mut items);
    let logs = crate::daylog::logs_dir(&desk.paths.data_dir);
    let log = tokio::task::spawn_blocking(move || latest_log(&logs).and_then(|p| read_tail(&p, LOG_LINES).ok()).unwrap_or_default()).await.unwrap_or_default();
    Json(Report {
        repo: desk.updater.repo.clone(),
        version: crate::VERSION.to_string(),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        build: desk.updater.install_kind().key(),
        items,
        log: r.redact(&log),
    })
    .into_response()
}

/// `GET /api/problems/about` — «Настройки → О программе»: версия, система, вид сборки, есть ли зеркало.
async fn about_route(State(desk): State<AppState>) -> Response {
    Json(serde_json::json!({
        "version": crate::VERSION,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "build": desk.updater.install_kind().key(),
        "repo": desk.updater.repo,
    }))
    .into_response()
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/problems", get(list_route)).route("/api/problems/report", get(report_route)).route("/api/problems/about", get(about_route))
}
