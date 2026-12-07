//! «Подключить»: проверка ключа, провайдер `bothub` в CLIProxy, ожидание моделей в списке панели.

use super::*;

/// Адрес OpenAI-совместимого API BotHub: с ним провайдер `bothub` заводится при подключении ключом.
pub const DEFAULT_BASE_URL: &str = "https://bothub.chat/api/v2/openai/v1";
/// Имя ключа в `keys.env` (учёт расхода и сверка моделей берут его же).
pub const KEY_NAME: &str = "BOTHUB_API_KEY";

/// Ключ BotHub не подошёл или BotHub не ответил — ключ при этом не сохраняется. Код ошибки — шаг
/// для строки диагностики: `bothub-rejected` (401/403), `bothub-payment` (402), `bothub-error`,
/// `bothub-unreachable`.
pub async fn check_key(ctx: &Ctx, base_url: &str, key: &str) -> Result<usize, ConnectError> {
    let secrets = vec![key.to_string()];
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let res = ctx
        .http
        .get(&url)
        .bearer_auth(key)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| ConnectError::new(422, "bothub-unreachable", format!("BotHub не отвечает: {}. Проверьте интернет и повторите", redact(&e.to_string(), &secrets))))?;
    let status = res.status();
    match status.as_u16() {
        401 | 403 => return Err(ConnectError::new(422, "bothub-rejected", format!("BotHub не принял ключ (ответ {}). Скопируйте ключ API заново в личном кабинете BotHub", status.as_u16()))),
        402 => return Err(ConnectError::new(422, "bothub-payment", "BotHub ответил 402: на счёте BotHub нет средств или тариф не даёт API. Пополните баланс в личном кабинете и нажмите «Подключить» ещё раз")),
        _ if !status.is_success() => return Err(ConnectError::new(422, "bothub-error", format!("BotHub ответил {} на проверку ключа. Повторите позже", status.as_u16()))),
        _ => {}
    }
    let v: Value = res.json().await.map_err(|_| ConnectError::new(422, "bothub-error", "ответ BotHub на проверку ключа не JSON"))?;
    Ok(parse_upstream(&v).ids.len())
}

/// Итог подключения: что получилось и что делать дальше.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Connected {
    pub provider_added: bool,
    /// Префикс провайдера: модели в списке — `<prefix>/<модель>`.
    pub prefix: String,
    /// Сколько моделей отдал BotHub при проверке ключа.
    pub upstream: usize,
    pub report: Report,
    /// Моделей Bothub в выборе модели панели (`None` — список не перечитывался).
    pub visible: Option<usize>,
    /// Почему список моделей панели не получен (CLIProxy не ответил на `/v1/models` и т. п.).
    pub list_error: Option<String>,
    /// Итог одной строкой — его владелец и пришлёт, если что-то не так.
    pub summary: String,
    /// Подключено, но моделей в выборе нет: строка — предупреждение.
    pub warning: bool,
    /// Панель ходила к CLIProxy не на тот адрес (был этот) — `CLIPROXY_BASE_URL` исправлен.
    pub base_url_fixed: Option<String>,
    /// Как модели попали в список: сам перечитал конфиг, перезапуск или не попали.
    pub pickup: Option<Pickup>,
}

/// Ошибка подключения: код ответа, шаг (`code`) и текст для человека.
#[derive(Debug)]
pub struct ConnectError {
    pub status: u16,
    /// `empty-key`, `bad-key`, `bothub-*` ([`check_key`]), `keys-write`, `cliproxy-missing`,
    /// `cliproxy-stopped`, `no-management-key`, `management-rejected`, `management-off`,
    /// `cliproxy-unreachable`, `cliproxy-error`, `provider-write`, `sync-failed`.
    pub code: &'static str,
    pub message: String,
}

impl ConnectError {
    fn new(status: u16, code: &'static str, message: impl Into<String>) -> ConnectError {
        ConnectError { status, code, message: message.into() }
    }
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Сколько ждать, пока CLIProxy сам перечитает `config.yaml` после записи провайдера (hot-reload).
pub const RELOAD_TIMEOUT: Duration = Duration::from_secs(20);
const RELOAD_POLL: Duration = Duration::from_millis(750);

/// Как модели Bothub попали в список выбора панели после «Подключить».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pickup {
    /// CLIProxy перечитал конфиг сам — без перезапусков.
    HotReload,
    /// Сам не перечитал за [`RELOAD_TIMEOUT`]: запасной путь — перезапуск CLIProxy.
    Restart,
    /// Моделей в списке нет и после перезапуска (или перезапуск не помог / не удался).
    Missing,
}

/// «Подключить»: проверить ключ у BotHub → сохранить в `keys.env` → завести провайдера `bothub` с
/// префиксом `bothub` в CLIProxy (или обновить ключ) → подтянуть модели существующей сверкой →
/// дождаться, пока CLIProxy перечитает конфиг (опрос `/v1/models`), → кэш моделей панели свежий,
/// фронт получает `models-changed`. Перезапуск CLIProxy — только если он не перечитал конфиг сам.
/// CLIProxy не запущен — ключ всё равно сохранён (проверка прошла), и текст ошибки говорит, что
/// запустить.
pub async fn connect(desk: &crate::desk::Desk, key: &str) -> Result<Connected, ConnectError> {
    let ctx = Ctx::from_desk(desk);
    let restart_ctx = ctx.clone();
    let restart = move || async move {
        let d = super::super::detect::detect(&restart_ctx).await;
        super::super::service::restart(&restart_ctx, &d).await.map(|_| ())
    };
    connect_desk(desk, &ctx, &inputs_of(desk), key, DEFAULT_BASE_URL, RELOAD_TIMEOUT, restart).await
}

/// [`connect`] с заданными окружением и перезапуском (в тестах — подделки).
pub async fn connect_desk<R, RF>(desk: &crate::desk::Desk, ctx: &Ctx, inputs: &Inputs, key: &str, new_base_url: &str, timeout: Duration, restart: R) -> Result<Connected, ConnectError>
where
    R: FnOnce() -> RF,
    RF: std::future::Future<Output = anyhow::Result<()>>,
{
    let d = super::super::detect::detect(ctx).await;
    let mut c = connect_with(ctx, &d, &desk.paths.data_dir, inputs, key, new_base_url).await?;
    let pickup = await_models(&mut c, timeout, RELOAD_POLL, || crate::models::model_list(desk, true), restart).await;
    c.pickup = Some(pickup);
    desk.bus.emit(crate::types::DeskEvent::ModelsChanged);
    finish(&mut c);
    Ok(c)
}

/// Ждать модели Bothub в списке панели: опрос `list` (свежий `/v1/models` мимо кэша) до `timeout`.
/// Не появились, а BotHub модели дал — CLIProxy не перечитал конфиг: перезапуск (в журнал) и
/// снова опрос.
pub async fn await_models<L, LF, R, RF>(c: &mut Connected, timeout: Duration, poll: Duration, mut list: L, restart: R) -> Pickup
where
    L: FnMut() -> LF,
    LF: std::future::Future<Output = anyhow::Result<crate::models::ModelsInfo>>,
    R: FnOnce() -> RF,
    RF: std::future::Future<Output = anyhow::Result<()>>,
{
    if poll_visible(c, timeout, poll, &mut list).await {
        return Pickup::HotReload;
    }
    if c.report.total == 0 {
        return Pickup::Missing; // BotHub не дал моделей чата — перезапуск не поможет
    }
    tracing::warn!("BotHub: CLIProxy не перечитал config.yaml за {} с — перезапускаю его (запасной путь)", timeout.as_secs());
    if let Err(e) = restart().await {
        tracing::warn!("BotHub: перезапуск CLIProxy не удался: {e:#}");
        c.list_error = Some(format!("CLIProxy не перечитал конфиг, а перезапуск не удался: {e:#}"));
        return Pickup::Missing;
    }
    if poll_visible(c, timeout, poll, &mut list).await {
        tracing::info!("BotHub: модели появились после перезапуска CLIProxy");
        Pickup::Restart
    } else {
        Pickup::Missing
    }
}

async fn poll_visible<L, LF>(c: &mut Connected, timeout: Duration, poll: Duration, list: &mut L) -> bool
where
    L: FnMut() -> LF,
    LF: std::future::Future<Output = anyhow::Result<crate::models::ModelsInfo>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match list().await {
            Ok(info) => {
                c.visible = Some(count_bothub(&info.models));
                c.list_error = info.error.filter(|_| !info.ok);
            }
            Err(e) => c.list_error = Some(format!("{e:#}")),
        }
        if c.visible.unwrap_or(0) > 0 {
            return true;
        }
        if tokio::time::Instant::now() + poll > deadline {
            return false;
        }
        tokio::time::sleep(poll).await;
    }
}

/// Адрес и ключ BotHub для прямых запросов панели (эмбеддинги, `crate::embed`).
#[derive(Clone)]
pub struct Credentials {
    pub base_url: String,
    pub key: String,
    /// Откуда ключ: `cliproxy` (провайдер `bothub`) или `keys.env`.
    pub from: &'static str,
}

/// Ключ — как у сверки: провайдера `bothub` в CLIProxy, иначе [`KEY_NAME`] (окружение или
/// `keys.env`); адрес — провайдера (прослойку панели минуем), иначе [`DEFAULT_BASE_URL`]. Ключа нет —
/// `None`.
pub async fn credentials(desk: &crate::desk::Desk) -> Option<Credentials> {
    let ctx = Ctx::from_desk(desk);
    let d = super::super::detect::detect(&ctx).await;
    let src = if d.reachable { Api::new(&ctx, &d.base_url).mgmt(reqwest::Method::GET, "/openai-compatibility", None).await.ok().and_then(|v| source(&v)) } else { None };
    let base = src.as_ref().map(|s| s.base_url.trim().trim_end_matches('/').to_string()).filter(|b| !b.is_empty() && !b.contains(crate::bothub_usage::RELAY_PATH)).unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    match src.and_then(|s| s.key) {
        Some(key) => Some(Credentials { base_url: base, key, from: "cliproxy" }),
        None => crate::cliproxy::env_or_keys(&*desk.env, KEY_NAME).map(|key| Credentials { base_url: base, key, from: "keys.env" }),
    }
}

/// Модели Bothub в списке панели: группа `bothub` (префикс `bothub/` или `owned_by: bothub`).
pub fn count_bothub(models: &[crate::models::ModelEntry]) -> usize {
    models.iter().filter(|m| m.provider == PROVIDER).count()
}

/// Строка итога и признак предупреждения.
pub(super) fn finish(c: &mut Connected) {
    let r = &c.report;
    let head = if c.provider_added { "Провайдер BotHub добавлен в CLIProxy" } else { "Ключ BotHub обновлён" };
    let images = if r.images.total > 0 { format!(" и {} изображений", r.images.total) } else { String::new() };
    let mut fixed = if r.prefix_fixed { format!(" Префикс {}/ возвращён: раньше модели BotHub шли в список без подписи BotHub.", c.prefix) } else { String::new() };
    if c.pickup == Some(Pickup::Restart) {
        fixed.push_str(" CLIProxy сам не перечитал конфиг — перезапущен.");
    }
    if let Some(old) = &c.base_url_fixed {
        fixed.push_str(&format!(" Адрес CLIProxy для списка моделей исправлен: панель ходила на {old}, а прокси слушает другой порт."));
    }
    let provider = format!("у BotHub {} моделей, в провайдере {}: {} чата{images}", c.upstream, c.prefix, r.total);
    match c.visible {
        Some(n) if n > 0 => {
            c.warning = false;
            c.summary = format!("{head}: {provider}, в выборе модели — {n} (группа Bothub, {}/…).{fixed}", c.prefix);
        }
        _ => {
            c.warning = true;
            let why = c.list_error.clone().unwrap_or_else(|| "CLIProxy не отдаёт эти модели на /v1/models и после перезапуска".into());
            c.summary = format!("{head}: {provider}, но в выборе модели их нет — {why}. Нажмите «Синхронизировать сейчас» через минуту; не помогло — пришлите эту строку.{fixed}");
        }
    }
}

/// [`connect`] без панели: CLIProxy уже найден (`d`), список моделей панели не проверяется.
/// `new_base_url` — адрес нового провайдера ([`DEFAULT_BASE_URL`]; в тестах — подделка).
pub async fn connect_with(ctx: &Ctx, d: &super::super::detect::Detected, data_dir: &Path, inputs: &Inputs, key: &str, new_base_url: &str) -> Result<Connected, ConnectError> {
    let key = key.trim();
    if key.is_empty() {
        return Err(ConnectError::new(400, "empty-key", "Вставьте ключ API BotHub"));
    }
    if key.contains(char::is_whitespace) || key.contains(['\'', '"']) {
        return Err(ConnectError::new(400, "bad-key", "Ключ — одна строка без пробелов и кавычек"));
    }
    let secrets = vec![key.to_string()];
    let fail = |status: u16, code: &'static str, e: anyhow::Error| ConnectError::new(status, code, redact(&format!("{e:#}"), &secrets));
    let api = Api::new(ctx, &d.base_url);
    // Провайдер `bothub`, если он уже есть (его адрес — в том числе прослойка расхода — сохраняется).
    let existing = if d.reachable && api.management_key.is_some() { providers_of(&api).await } else { Ok(None) };
    let base_url = existing.as_ref().ok().and_then(|p| p.as_ref()).map(|p| p.base_url.clone()).filter(|b| !b.is_empty()).unwrap_or_else(|| new_base_url.to_string());
    let check_url = if base_url.contains(crate::bothub_usage::RELAY_PATH) { inputs.relay_upstream.clone() } else { base_url.clone() };
    let upstream = check_key(ctx, &check_url, key).await?;
    super::super::core::write_key(ctx, KEY_NAME, key).map_err(|e| fail(500, "keys-write", e.context(format!("Ключ BotHub не записан в {}", ctx.keys_file.display()))))?;
    if !d.reachable {
        let (code, why) = if d.binary.is_none() { ("cliproxy-missing", "CLIProxy не установлен") } else { ("cliproxy-stopped", "CLIProxy не запущен") };
        return Err(ConnectError::new(409, code, format!("Ключ принят и сохранён, но {why} (порт {}): установите и запустите CLIProxy выше на этой странице и нажмите «Подключить» ещё раз", d.port)));
    }
    let base_url_fixed = super::super::core::align_base_url(ctx, d).map_err(|e| fail(500, "keys-write", e.context("Адрес CLIProxy не записан в keys.env")))?;
    if api.management_key.is_none() {
        return Err(ConnectError::new(409, "no-management-key", format!("Ключ принят и сохранён, но у CLIProxy нет ключа управления (CLIPROXY_MANAGEMENT_KEY в {}): задайте его в блоке «Ключи» выше и нажмите «Подключить» ещё раз", ctx.keys_file.display())));
    }
    let existing = existing?;
    let provider_added = existing.is_none();
    // Провайдер прежней сборки без префикса: префикс возвращается здесь же, до сверки.
    let prefix_was_missing = existing.as_ref().is_some_and(|p| !has_prefix(p.prefix.as_deref()));
    let prefix = prefix_or_default(existing.as_ref().and_then(|p| p.prefix.as_deref()));
    let edit = mgmt::ProviderEdit { name: PROVIDER.into(), base_url, prefix: Some(prefix.clone()), disabled: Some(false), api_key: Some(key.to_string()), models: None };
    mgmt::save_provider(&api, &edit).await.map_err(|e| fail(502, "provider-write", e.context("Ключ принят и сохранён, но провайдер в CLIProxy не записался")))?;
    let mut report = sync(&api, data_dir, &Inputs { env_key: Some(key.to_string()), ..inputs.clone() }, "connect", false).await;
    report.prefix_fixed |= prefix_was_missing;
    if let Some(e) = report.error.as_deref().filter(|_| !report.ok) {
        return Err(ConnectError::new(502, "sync-failed", format!("Провайдер BotHub добавлен, но модели не подтянулись: {e}. Нажмите «Синхронизировать сейчас» позже")));
    }
    Ok(Connected { provider_added, prefix, upstream, report, visible: None, list_error: None, summary: String::new(), warning: false, base_url_fixed, pickup: None })
}

/// Провайдер `bothub` в CLIProxy. Ошибка — управляющий API не пустил или не ответил: код для
/// строки диагностики.
async fn providers_of(api: &Api<'_>) -> Result<Option<ProviderInfoLite>, ConnectError> {
    let v = match api.mgmt_status(reqwest::Method::GET, "/openai-compatibility", None).await {
        Ok(Ok(v)) => v,
        Ok(Err((401 | 403, _))) => {
            return Err(ConnectError::new(409, "management-rejected", "Ключ принят и сохранён, но CLIProxy не принял ключ управления: CLIPROXY_MANAGEMENT_KEY в keys.env не совпадает с secret-key в config.yaml. Задайте ключ управления заново в блоке «Ключи» выше и нажмите «Подключить» ещё раз"))
        }
        Ok(Err((404, _))) => {
            return Err(ConnectError::new(409, "management-off", "Ключ принят и сохранён, но управляющий API CLIProxy выключен (в config.yaml нет secret-key): задайте ключ управления в блоке «Ключи» выше и нажмите «Подключить» ещё раз"))
        }
        Ok(Err((status, msg))) => return Err(ConnectError::new(502, "cliproxy-error", format!("Ключ принят и сохранён, но CLIProxy ответил {status}: {msg}"))),
        Err(e) => return Err(ConnectError::new(502, "cliproxy-unreachable", format!("Ключ принят и сохранён, но {e:#}"))),
    };
    Ok(mgmt::parse_providers(&v).into_iter().find(|p| p.name == PROVIDER).map(|p| ProviderInfoLite { base_url: p.base_url, prefix: p.prefix }))
}

struct ProviderInfoLite {
    base_url: String,
    prefix: Option<String>,
}
