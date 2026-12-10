//! Маршрутизатор моделей: модель не Claude (по умолчанию Grok 4.7) читает задачу доски и выбирает,
//! какая модель её выполнит. Учитывает, что Claude по своим правилам может не выполнить, лимиты
//! подписки Claude (и остановку на 95 %), квоту Cursor и расход BotHub. Решение хранится у задачи
//! (`task_models.rs`), агент задачи запускается на этой модели (`board/session/`).
//!
//! Запрос идёт в CLIProxy по OpenAI `/v1/chat/completions` с клиентским ключом. Ответ — только JSON
//! `{model, reason, refusal_risk_claude, alternatives}`; модель проверяется по списку CLIProxy.
//! Нет маршрутизатора, таймаут, мусор в ответе — запасное решение: модель доски по умолчанию.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::Offset;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::task_models::{choice, ProjectModels, AUTO};
use crate::claude_stop::{is_claude_account, is_claude_subscription};
use crate::config::WorkProject;
use crate::models::ModelEntry;
use crate::types::{AgtxTask, LimitsInfo};

/// Ключ `router` в `desk.config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouterConfig {
    /// `enabled: false` — «Авто» не по умолчанию, маршрутизатор не вызывается.
    pub enabled: bool,
    /// Модели-маршрутизаторы по порядку (`model` — строка или список, плюс `fallbackModels`):
    /// первая, что нашлась в списке CLIProxy и ответила, решает; не ответила — следующая.
    /// Ищутся по id или семейству (`grok-4-7`, `xai/grok-4.7`, `grok-4.7-…`). Модели Claude не годятся.
    pub models: Vec<String>,
    /// Таймаут запроса, с (`timeoutSeconds`, по умолчанию 20).
    pub timeout_secs: u64,
    /// Можно выбирать модели с оплатой по факту (BotHub) для работы (`allowPaid`, по умолчанию нет):
    /// без этого маршрутизатор их не видит и не переводит туда работу сам.
    pub allow_paid: bool,
    /// Сначала быстрый выбор решателем (`crate::decide`, [`fast`]); `decide: false` — сразу маршрутизатор.
    pub decide: bool,
}

/// По умолчанию Grok 4.7 через Cursor (месячная квота), запасной — через BotHub (оплата по факту).
pub const DEFAULT_ROUTERS: &[&str] = &["cursor/grok-4.7-low-fast", "bothub/grok-4.7"];

fn model_list(v: &Value) -> Vec<String> {
    let one = |x: &Value| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    match v {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        other => one(other).into_iter().collect(),
    }
}

impl Default for RouterConfig {
    fn default() -> Self {
        RouterConfig { enabled: true, models: DEFAULT_ROUTERS.iter().map(|s| s.to_string()).collect(), timeout_secs: 20, allow_paid: false, decide: true }
    }
}

impl RouterConfig {
    pub fn from_config(v: &Value) -> RouterConfig {
        let d = RouterConfig::default();
        RouterConfig {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(d.enabled),
            models: {
                let mut m = model_list(v.get("model").unwrap_or(&Value::Null));
                if m.is_empty() {
                    m = d.models;
                }
                for f in model_list(v.get("fallbackModels").unwrap_or(&Value::Null)) {
                    if !m.contains(&f) {
                        m.push(f);
                    }
                }
                m
            },
            timeout_secs: v.get("timeoutSeconds").and_then(Value::as_u64).map(|n| n.clamp(3, 120)).unwrap_or(d.timeout_secs),
            allow_paid: v.get("allowPaid").and_then(Value::as_bool).unwrap_or(false),
            decide: v.get("decide").and_then(Value::as_bool).unwrap_or(d.decide),
        }
    }
}

/// Решение маршрутизатора по задаче.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    /// Выбранная модель; `None` — не выбрал (запасное решение: модель по умолчанию).
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reason: String,
    /// `low`, `medium`, `high`.
    #[serde(default)]
    pub refusal_risk_claude: Option<String>,
    #[serde(default)]
    pub alternatives: Vec<String>,
    /// Какая модель решала.
    #[serde(default)]
    pub router: Option<String>,
    /// Запасное решение: маршрутизатора нет, он не ответил или ответил не по делу.
    #[serde(default)]
    pub fallback: bool,
    #[serde(default)]
    pub error: Option<String>,
    /// Хэш заголовка и описания: правка задачи — повод решать заново.
    #[serde(default)]
    pub revision: String,
    /// Claude был остановлен на 95 %, когда решали.
    #[serde(default)]
    pub claude_stopped: bool,
    #[serde(default)]
    pub at: String,
    /// Модель отличается от прежнего решения (повтор при запуске).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// Быстрый выбор (`fast.rs`) не решил — почему; `None` — решил он или его не спрашивали.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<String>,
    /// Сколько решали, мс.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ms: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Что маршрутизатор знает о задаче.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RouterTask {
    pub title: String,
    pub description: String,
    pub attachments: Vec<String>,
    pub project: String,
    pub stack: Vec<String>,
    pub phase: String,
    /// Итоги моделей в этом проекте (`board::phase_model::stats`): сжато, для правила 8.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub model_stats: Vec<Value>,
}

/// Модели, лимиты и расход на момент решения.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouterContext {
    pub models: Vec<ModelEntry>,
    pub limits: Option<LimitsInfo>,
    pub claude_stopped: bool,
    pub claude_until: Option<String>,
    /// (токенов за месяц, квота `cursor.monthlyTokens`).
    pub cursor: Option<(u64, Option<u64>)>,
    /// (запросов, стоимость, капсы) BotHub за 30 дней.
    pub bothub: Option<(u64, f64, f64)>,
    /// `router.allowPaid`: модели с оплатой по факту можно выбирать для работы.
    pub allow_paid: bool,
    /// Модели доски проекта (по умолчанию, цепочка запасных, фазы, свои у задач): из них —
    /// быстрый выбор (`fast.rs`); пусто — из всех [`choosable`].
    pub preferred: Vec<String>,
    /// Язык панели: на нём маршрутизатор пишет `reason`, который видит владелец.
    pub lang: crate::i18n::Lang,
}

/// Модель с оплатой по факту (BotHub): маршрутизатор берёт её для работы только с `router.allowPaid`.
/// Копии моделей BotHub без префикса (`owned_by: bothub`) — тоже BotHub.
pub fn is_paid(m: &ModelEntry) -> bool {
    m.provider == "bothub" || crate::models::route_of(&m.id) == Some("bothub") || m.owned_by.as_deref().is_some_and(|o| o.eq_ignore_ascii_case("bothub"))
}

/// Модели, из которых маршрутизатор выбирает: рабочие, а платные по факту — только если разрешено.
pub fn choosable(ctx: &RouterContext) -> impl Iterator<Item = &ModelEntry> {
    ctx.models.iter().filter(|m| m.available && (ctx.allow_paid || !is_paid(m)))
}

/// Ревизия задачи: заголовок и описание.
pub fn revision(title: &str, description: Option<&str>) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(title.as_bytes());
    h.update([0]);
    h.update(description.unwrap_or("").as_bytes());
    hex::encode(h.finalize())[..16].to_string()
}

/// Имена файлов из блока «Вложения:» описания (пути панель дописывает туда сама).
pub fn attachment_names(description: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in description.lines() {
        let l = line.trim();
        if l == "Вложения:" {
            inside = true;
            continue;
        }
        if inside {
            if l.starts_with('/') {
                if let Some(name) = Path::new(l).file_name() {
                    out.push(name.to_string_lossy().into_owned());
                }
            } else if !l.is_empty() {
                inside = false;
            }
        }
    }
    out
}

fn family(id: &str) -> String {
    let id = id.to_ascii_lowercase();
    let id = id.rsplit('/').next().unwrap_or(&id).to_string();
    id.replace(['.', '_'], "-").trim_start_matches("x-ai-").trim_start_matches("xai-").to_string()
}

/// Модель-маршрутизатор в списке CLIProxy: точный id, иначе то же семейство (`grok-4.7` ≈
/// `grok-4-7`, `xai/grok-4.7`, `grok-4.7-fast`). Рабочие учётки впереди; модели Claude не берутся.
pub fn find_router_model(models: &[ModelEntry], wanted: &str) -> Option<String> {
    if is_claude_subscription(Some(wanted)) {
        return None;
    }
    // `cursor/grok-4.7-…`: с префиксом ищем только у того же провайдера.
    let prefix = wanted.rsplit_once('/').map(|(p, _)| format!("{}/", p.to_ascii_lowercase()));
    let ok = |m: &&ModelEntry| {
        m.provider != "claude"
            && !is_claude_subscription(Some(&m.id))
            && prefix.as_deref().is_none_or(|p| m.id.to_ascii_lowercase().starts_with(p))
    };
    let mut list: Vec<&ModelEntry> = models.iter().filter(ok).collect();
    list.sort_by_key(|m| !m.available);
    if let Some(m) = list.iter().find(|m| m.id.eq_ignore_ascii_case(wanted)) {
        return Some(m.id.clone());
    }
    let f = family(wanted);
    let mut hits: Vec<&&ModelEntry> = list.iter().filter(|m| family(&m.id) == f || family(&m.id).starts_with(&format!("{f}-"))).collect();
    hits.sort_by_key(|m| (!m.available, family(&m.id) != f, m.id.len()));
    hits.first().map(|m| m.id.clone())
}

/// Чем платится модель и как у неё с инструментами (для подсказки маршрутизатору).
pub fn model_note(m: &ModelEntry) -> (&'static str, &'static str) {
    let claude = crate::models::family_of(&m.id) == "claude";
    match m.provider.as_str() {
        "bothub" if claude => (
            "Claude через BotHub: оплата по факту за каждый запрос, не подписка Claude — остановка на 95 % его не касается, можно выбирать, когда подписка остановлена",
            "инструменты через перевод CLIProxy (OpenAI); для агента не проверено",
        ),
        "cursor" if claude => ("Claude через Cursor: месячная квота Cursor, не подписка Claude — остановка на 95 % его не касается", "инструменты через перевод CLIProxy; для агента не проверено"),
        "claude" => ("подписка Claude: окна 5 ч и неделя, при 95 % панель останавливает Claude", "инструменты Claude Code родные"),
        "cursor" => ("месячная квота Cursor", "инструменты через перевод CLIProxy; для агента не проверено"),
        "bothub" => ("BotHub: оплата по факту за каждый запрос", "инструменты через перевод CLIProxy (OpenAI); для агента не проверено"),
        _ => ("учётка провайдера в CLIProxy (подписка или ключ)", "инструменты через перевод CLIProxy; для агента не проверено"),
    }
}

const POLICY: &str = "You are a model router for coding agents. The agent is Claude Code CLI \
(tools: reading and editing files, Bash, git), but the model behind it can be any from the list: \
CLIProxy translates requests to other providers. Read the task and pick one model from the list.\n\
Rules:\n\
1. Hard code work (architecture, debugging, many files) goes to Claude by default while its \
limits are below the threshold and Claude is not stopped.\n\
2. If the Claude subscription is stopped at 95 % or a window is near the threshold, do not pick Claude subscription models \
(provider claude). Claude via BotHub or Cursor (provider bothub/cursor, prefixed id) bypasses the subscription \
and stays a valid choice: BotHub is pay-as-you-go, Cursor uses its quota.\n\
3. Tasks Claude may refuse or do poorly under its policies (explicit content, \
some security and offensive-tooling tasks, grey-zone scraping, image \
generation, etc.) go to another suitable model, with refusal_risk_claude medium or high.\n\
4. Long mechanical edits where a simpler model suffices go to a cheaper model. Phases planning \
and review — a strong model; running on a concrete plan — may be cheaper.\n\
5. Mind spending: Cursor's monthly quota, BotHub pay-as-you-go. BotHub models are in the list only if \
the owner allowed paid ones (router.allowPaid); pick them when others do not fit.\n\
6. The agent needs tools: do not pick models that clearly cannot call tools.\n\
7. Only models from the list, ids verbatim.\n\
8. task.model_stats — model results in this project (n — tasks, ok — share that reached Done, ret — returns \
per task, usd and min — average cost and time): other things equal, pick the model with better results; do not pick a model with \
poor results (many returns, low ok) for a similar task.\n\
Reply with ONLY JSON, no text around it: {\"model\": \"<id from the list>\", \"reason\": \"<1–2 sentences \
in {lang}>\", \"refusal_risk_claude\": \"low|medium|high\", \"alternatives\": [\"<id>\", …]}";

fn pct(u: Option<f64>) -> Value {
    u.map(|u| json!((u * 100.0).round())).unwrap_or(Value::Null)
}

/// Тело запроса к маршрутизатору (OpenAI Chat Completions).
pub fn build_request(router_model: &str, task: &RouterTask, ctx: &RouterContext) -> Value {
    let mut by_provider: Vec<(String, Vec<Value>)> = Vec::new();
    for m in choosable(ctx) {
        let (cost, tools) = model_note(m);
        let entry = json!({ "id": m.id, "label": m.label, "cost": cost, "tools": tools });
        match by_provider.iter_mut().find(|(p, _)| *p == m.provider) {
            Some((_, list)) => list.push(entry),
            None => by_provider.push((m.provider.clone(), vec![entry])),
        }
    }
    let claude: Vec<Value> = ctx
        .limits
        .iter()
        .flat_map(|l| l.accounts.iter())
        .filter(|a| is_claude_account(a))
        .map(|a| {
            let mut w = json!({ "account": a.label, "disabled": a.disabled, "5h_percent": pct(a.five_hour.utilization), "7d_percent": pct(a.seven_day.utilization) });
            for o in &a.other_windows {
                w[format!("{}_percent", o.key)] = pct(o.utilization);
            }
            w
        })
        .collect();
    let limits = json!({
        "claude": {
            "stopped_at_95_percent": ctx.claude_stopped,
            "stopped_until": ctx.claude_until,
            "accounts": claude,
        },
        "cursor": ctx.cursor.map(|(used, quota)| json!({ "month_tokens": used, "month_quota": quota })),
        "bothub_30_days": ctx.bothub.map(|(n, cost, caps)| json!({ "requests": n, "cost": cost, "caps": caps })),
    });
    let user = json!({
        "task": task,
        "models": by_provider.into_iter().map(|(p, list)| json!({ "provider": p, "models": list })).collect::<Vec<_>>(),
        "limits": limits,
    });
    json!({
        "model": router_model,
        "temperature": 0,
        "max_tokens": 400,
        "stream": false,
        "messages": [
            { "role": "system", "content": POLICY.replace("{lang}", ctx.lang.tr("Russian", "English")) },
            { "role": "user", "content": serde_json::to_string_pretty(&user).unwrap_or_default() },
        ],
    })
}

/// Разобрать ответ маршрутизатора: JSON (можно в ```-блоке), модель — из списка доступных.
pub fn parse_decision(text: &str, available: &[String]) -> anyhow::Result<Decision> {
    let start = text.find('{').ok_or_else(|| anyhow::anyhow!("в ответе нет JSON"))?;
    let end = text.rfind('}').ok_or_else(|| anyhow::anyhow!("в ответе нет JSON"))?;
    let v: Value = serde_json::from_str(&text[start..=end]).map_err(|e| anyhow::anyhow!("ответ не JSON: {e}"))?;
    let raw = v.get("model").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let model = available
        .iter()
        .find(|a| a.as_str() == raw)
        .or_else(|| available.iter().find(|a| a.eq_ignore_ascii_case(raw)))
        .ok_or_else(|| anyhow::anyhow!("модели «{raw}» нет в списке CLIProxy"))?
        .clone();
    let risk = v.get("refusal_risk_claude").and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase()).filter(|s| matches!(s.as_str(), "low" | "medium" | "high"));
    let alternatives = v
        .get("alternatives")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|s| available.iter().any(|x| x == s) && *s != model).map(String::from).collect())
        .unwrap_or_default();
    let reason: String = v.get("reason").and_then(Value::as_str).unwrap_or("").trim().chars().take(400).collect();
    Ok(Decision { model: Some(model), reason, refusal_risk_claude: risk, alternatives, ..Decision::default() })
}

// ---------- траты служебных вызовов ----------

/// Метка трат служебного вызова: проект (`""` — без проекта) и вид (этап хода в журнале трат вне доски).
#[derive(Debug, Clone)]
pub struct SpendTag {
    pub pid: String,
    pub kind: String,
}

tokio::task_local! {
    static SPEND: SpendTag;
}

/// Панель, в журнал которой пишутся траты служебных вызовов (последняя созданная).
static SPEND_DESK: std::sync::RwLock<std::sync::Weak<crate::Desk>> = std::sync::RwLock::new(std::sync::Weak::new());

/// Куда писать траты служебных вызовов ([`ask_json`]).
pub fn set_spend_desk(desk: &Arc<crate::Desk>) {
    *SPEND_DESK.write().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(desk);
}

/// Вызовы модели внутри `f` записываются в траты проекта `pid` с видом `kind`
/// (`service/<что>`; без метки — [`crate::board::metrics::PHASE_SERVICE`] без проекта).
pub async fn spend_as<F: std::future::Future>(pid: &str, kind: &str, f: F) -> F::Output {
    SPEND.scope(SpendTag { pid: pid.to_string(), kind: kind.to_string() }, f).await
}

/// Ход журнала трат из `usage` ответа: Chat Completions (`prompt_tokens`, `completion_tokens`,
/// `prompt_tokens_details.cached_tokens`) или Anthropic (`input_tokens`, `cache_read_input_tokens`,
/// `cache_creation_input_tokens`). Стоимость — по таблице цен при сводке. `None` — токенов нет.
pub fn usage_turn(model: &str, usage: &Value, phase: &str, ms: u64) -> Option<crate::board::metrics::Turn> {
    let n = |k: &str| usage.pointer(k).and_then(Value::as_u64).unwrap_or(0);
    let (input, output, cache_read, cache_write) = if usage.get("prompt_tokens").is_some() {
        let cached = n("/prompt_tokens_details/cached_tokens");
        (n("/prompt_tokens").saturating_sub(cached), n("/completion_tokens"), cached, 0)
    } else {
        (n("/input_tokens"), n("/output_tokens"), n("/cache_read_input_tokens"), n("/cache_creation_input_tokens"))
    };
    (input + output + cache_read + cache_write > 0).then(|| crate::board::metrics::Turn {
        phase: phase.to_string(),
        model: model.to_string(),
        input,
        output,
        cache_read,
        cache_write,
        ms,
        ..Default::default()
    })
}

/// Записать траты удачного вызова в журнал трат вне доски.
fn record_spend(body: &Value, resp: &Value, ms: u64) {
    // Тесты создают много панелей сразу: их вызовы не должны попадать в журнал чужой.
    if cfg!(test) {
        return;
    }
    let Some(desk) = SPEND_DESK.read().unwrap_or_else(|e| e.into_inner()).upgrade() else { return };
    let tag = SPEND.try_with(Clone::clone).unwrap_or(SpendTag { pid: String::new(), kind: crate::board::metrics::PHASE_SERVICE.into() });
    let model = resp.get("model").or_else(|| body.get("model")).and_then(Value::as_str).unwrap_or("").trim();
    if let Some(turn) = resp.get("usage").and_then(|u| usage_turn(if model.is_empty() { "default" } else { model }, u, &tag.kind, ms)) {
        let pid = if tag.pid.is_empty() { crate::board::metrics::APP_PID } else { tag.pid.as_str() };
        desk.board.metrics.record_other(pid, turn);
    }
}

/// Текст ответа Chat Completions.
pub(crate) async fn ask(http: &reqwest::Client, base_url: &str, token: &str, body: &Value, timeout: Duration) -> anyhow::Result<String> {
    ask_full(http, base_url, token, body, timeout).await.map(|(text, _)| text)
}

/// Как [`ask`], плюс признак «ответ оборван по `max_tokens`» (`finish_reason: length`).
pub(crate) async fn ask_full(http: &reqwest::Client, base_url: &str, token: &str, body: &Value, timeout: Duration) -> anyhow::Result<(String, bool)> {
    let v = ask_json(http, base_url, token, body, timeout).await?;
    let content = v.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").to_string();
    if content.is_empty() {
        anyhow::bail!("пустой ответ");
    }
    let finish = v.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("");
    Ok((content, matches!(finish, "length" | "max_tokens")))
}

/// Весь ответ Chat Completions (с `logprobs`, если модель их дала); ошибка — `HTTP <код>: …`.
pub(crate) async fn ask_json(http: &reqwest::Client, base_url: &str, token: &str, body: &Value, timeout: Duration) -> anyhow::Result<Value> {
    let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
    let started = std::time::Instant::now();
    let send = http.post(&url).bearer_auth(token).json(body).timeout(timeout).send();
    let secs = timeout.as_secs();
    let net = |e: reqwest::Error| if e.is_timeout() { anyhow::anyhow!("таймаут {secs} с") } else { anyhow::anyhow!("CLIProxy: {e}") };
    let resp = match tokio::time::timeout(timeout, send).await {
        Ok(r) => r.map_err(net)?,
        Err(_) => anyhow::bail!("таймаут {} с", timeout.as_secs()),
    };
    let status = resp.status();
    let v: Value = match tokio::time::timeout(timeout, resp.json()).await {
        Ok(r) => r.map_err(net)?,
        Err(_) => anyhow::bail!("таймаут {} с", timeout.as_secs()),
    };
    if !status.is_success() {
        let msg = v.pointer("/error/message").and_then(Value::as_str).map(String::from).unwrap_or_else(|| v.to_string());
        anyhow::bail!("HTTP {status}: {}", msg.chars().take(300).collect::<String>());
    }
    record_spend(body, &v, started.elapsed().as_millis() as u64);
    Ok(v)
}

/// Решение по задаче. Всегда возвращает решение: при ошибке — запасное с причиной.
pub async fn decide(cfg: &RouterConfig, http: &reqwest::Client, base_url: &str, token: &str, task: &RouterTask, ctx: &RouterContext) -> Decision {
    let base = Decision { claude_stopped: ctx.claude_stopped, at: chrono::Utc::now().to_rfc3339(), ..Decision::default() };
    let mut routers: Vec<String> = Vec::new();
    for wanted in &cfg.models {
        if let Some(r) = find_router_model(&ctx.models, wanted) {
            if !routers.contains(&r) {
                routers.push(r);
            }
        }
    }
    if routers.is_empty() {
        let names = cfg.models.join(", ");
        return Decision {
            fallback: true,
            reason: format!("Маршрутизатора ({names}) нет в списке CLIProxy — модель доски по умолчанию."),
            error: Some(format!("{names}: не найден")),
            ..base
        };
    }
    let available: Vec<String> = choosable(ctx).map(|m| m.id.clone()).collect();
    let mut failures: Vec<String> = Vec::new();
    for router in &routers {
        let body = build_request(router, task, ctx);
        let result = match ask(http, base_url, token, &body, Duration::from_secs(cfg.timeout_secs)).await {
            Ok(text) => parse_decision(&text, &available),
            Err(e) => Err(e),
        };
        match result {
            Ok(mut d) => {
                if !failures.is_empty() {
                    d.reason = format!("{} (запасной маршрутизатор: {})", d.reason, failures.join("; "));
                }
                return Decision { router: Some(router.clone()), claude_stopped: base.claude_stopped, at: base.at, ..d };
            }
            Err(e) => failures.push(format!("{router}: {e:#}")),
        }
    }
    let last = routers.last().cloned();
    Decision {
        router: last,
        fallback: true,
        reason: format!("Маршрутизаторы не выбрали модель ({}) — модель доски по умолчанию.", failures.join("; ")),
        error: Some(failures.join("; ")),
        ..base
    }
}

/// Нужно ли решать заново: выбор «Авто», агент ещё не запускался, решения нет, задача изменилась
/// или Claude с тех пор остановили/запустили.
pub fn needs_route(p: &ProjectModels, task: &AgtxTask, router_on: bool, stopped: bool, launched: bool) -> bool {
    if task.status == "done" || launched {
        return false;
    }
    if choice(p, Some(&task.id), router_on).0.as_deref() != Some(AUTO) {
        return false;
    }
    let rev = revision(&task.title, task.description.as_deref());
    match p.routed.get(&task.id) {
        None => true,
        Some(d) => d.revision != rev || d.claude_stopped != stopped,
    }
}

// ---------- в панели ----------

/// Собрать модели, лимиты и расход.
pub async fn gather(desk: &crate::Desk) -> RouterContext {
    let mut models = crate::models::model_list(desk, false).await.map(|i| i.models).unwrap_or_default();
    desk.provider_health.annotate(&mut models);
    // Модели на остывании после переключения (лимит до сброса, 5xx, «не поддерживается») — тоже нет.
    desk.failover.annotate(&mut models);
    let limits = desk.limits.get(desk.env.clone(), false).await.ok();
    let until = desk.claude_stop.stopped_until().await;
    let now = chrono::Utc::now();
    let tz = chrono::Local::now().offset().fix();
    let names = HashMap::new();
    let cursor = {
        let s = crate::cursor_usage::summarize(&desk.cursor.store.records(), now, tz, &names, &desk.cursor.config);
        Some((s.month.total_tokens, s.monthly_tokens))
    };
    let bothub = {
        let records = desk.bothub.store.records();
        let (_, _, month, ..) = crate::bothub_usage::summarize(&records, now, tz, &names, 0);
        Some((month.requests, month.cost, month.caps))
    };
    RouterContext { models, limits, claude_stopped: until.is_some(), claude_until: until.flatten(), cursor, bothub, allow_paid: desk.allow_paid(), preferred: vec![], lang: desk.config().lang }
}

pub fn router_task(project: &WorkProject, t: &AgtxTask) -> RouterTask {
    let description = t.description.clone().unwrap_or_default();
    RouterTask {
        title: t.title.clone(),
        attachments: attachment_names(&description),
        description: description.chars().take(6000).collect(),
        project: project.name.clone(),
        stack: project.repos.iter().filter_map(|r| Path::new(r).file_name().map(|n| n.to_string_lossy().into_owned())).collect(),
        phase: if t.status == "backlog" { "backlog (ещё не начата)".into() } else { t.status.clone() },
        model_stats: vec![],
    }
}

/// Строка журнала `DATA_DIR/usage/router.jsonl`.
pub(crate) fn log(data_dir: &Path, project: &str, task: Option<&str>, title: &str, d: &Decision) {
    let dir = data_dir.join("usage");
    let line = json!({
        "ts": chrono::Utc::now().to_rfc3339(),
        "project": project,
        "task": task,
        "title": title,
        "router": d.router,
        "model": d.model,
        "reason": d.reason,
        "refusalRiskClaude": d.refusal_risk_claude,
        "alternatives": d.alternatives,
        "fallback": d.fallback,
        "error": d.error,
        "claudeStopped": d.claude_stopped,
        "quick": d.quick,
        "ms": d.ms,
    });
    let r = std::fs::create_dir_all(&dir).and_then(|_| {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("router.jsonl"))?;
        writeln!(f, "{line}")
    });
    if let Err(e) = r {
        tracing::warn!("router: не записать журнал: {e}");
    }
}

/// Модели, которыми доска проекта работает: по умолчанию (доски, проекта, Claude), из `claude.models`,
/// цепочек запасных моделей (задачи и чаты), моделей фаз и своих моделей задач, с итогами в проекте.
pub fn board_models(desk: &crate::Desk, pid: &str, task: &RouterTask) -> Vec<String> {
    let c = &desk.config();
    let mut out: Vec<String> = vec![c.board.default_model.clone()];
    out.extend(c.project(pid).and_then(|p| p.claude.model.clone()));
    out.extend(c.claude.model.clone());
    out.extend(c.claude.models.iter().map(|m| m.id.clone()));
    for role in [crate::failover::Role::Task, crate::failover::Role::Default] {
        out.extend(desk.failover.chain(Some(pid), role).0);
    }
    let phases = crate::board::tuning::get(desk, pid).phase_models;
    for ph in ["planning", "running", "review"] {
        if let crate::board::tuning::PhaseModel::Model(m) = phases.for_phase(ph) {
            out.push(m.clone());
        }
    }
    out.extend(desk.task_models.project(pid).tasks.values().cloned());
    out.extend(task.model_stats.iter().filter_map(|s| s.get("m").and_then(Value::as_str).map(String::from)));
    let mut uniq: Vec<String> = Vec::new();
    for m in out.into_iter().map(|m| m.trim().to_string()) {
        if !m.is_empty() && m != AUTO && !m.contains('*') && !uniq.contains(&m) {
            uniq.push(m);
        }
    }
    uniq
}

/// Решение в панели: быстрый выбор решателем проекта `pid` ([`fast`]), затем прежний маршрутизатор.
pub async fn decide_in(desk: &Arc<crate::Desk>, pid: &str, task: &RouterTask, ctx: &RouterContext) -> Decision {
    let cfg = &desk.config().router;
    match crate::cliproxy::cliproxy_target(&*desk.env) {
        Ok(target) => {
            let chain = if cfg.decide { crate::decide::chain(desk, &crate::decide::fast_models(desk, pid).await) } else { vec![] };
            let ctx = RouterContext { preferred: board_models(desk, pid, task), ..ctx.clone() };
            fast::decide_fast_first(&chain, cfg, &desk.http, &target.base_url, &target.token, task, &ctx).await
        }
        Err(e) => Decision { fallback: true, reason: format!("CLIProxy недоступен ({e:#}) — модель доски по умолчанию."), error: Some(format!("{e:#}")), claude_stopped: ctx.claude_stopped, at: chrono::Utc::now().to_rfc3339(), ..Decision::default() },
    }
}

/// Решить по одной задаче и сохранить решение.
pub async fn route_task(desk: &Arc<crate::Desk>, project: &WorkProject, t: &AgtxTask, ctx: &RouterContext) -> anyhow::Result<Decision> {
    let mut rt = router_task(project, t);
    rt.model_stats = crate::board::phase_model::stats_json(&crate::board::phase_model::stats(desk, &project.id));
    let mut d = decide_in(desk, &project.id, &rt, ctx).await;
    d.revision = revision(&t.title, t.description.as_deref());
    let prev = desk.task_models.project(&project.id).routed.get(&t.id).and_then(|p| p.model.clone());
    d.changed = prev.is_some() && prev != d.model;
    log(&desk.paths.data_dir, &project.id, Some(&t.id), &t.title, &d);
    let stored = d.clone();
    desk.task_models.update(&project.id, |p| {
        p.routed.insert(t.id.clone(), stored);
    })?;
    Ok(d)
}

/// Чат: выбрать модель для первого сообщения новой сессии (решение не хранится, только журнал).
pub async fn choose_for_chat(desk: &Arc<crate::Desk>, project_id: &str, project_name: &str, text: &str) -> Decision {
    let ctx = gather(desk).await;
    let task = RouterTask {
        title: text.lines().next().unwrap_or("").chars().take(120).collect(),
        description: text.chars().take(6000).collect(),
        project: project_name.to_string(),
        phase: "чат (первое сообщение)".into(),
        ..RouterTask::default()
    };
    let d = decide_in(desk, project_id, &task, &ctx).await;
    log(&desk.paths.data_dir, project_id, None, &task.title, &d);
    d
}

pub mod fast;

#[cfg(test)]
mod tests;
