//! Работа с запущенным прокси: управляющий API (`/v0/management/…`: учётки, провайдеры с
//! API-ключами, журнал) и OpenAI-совместимый `/v1/models`. Ключи провайдеров наружу не уходят.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::core::{read_keys, redact, Ctx, CLIENT_KEY, MANAGEMENT_KEY};

/// Адрес и ключи для запросов к прокси.
pub struct Api<'a> {
    pub ctx: &'a Ctx,
    pub base: String,
    pub client_key: Option<String>,
    pub management_key: Option<String>,
}

impl<'a> Api<'a> {
    pub fn new(ctx: &'a Ctx, base: &str) -> Api<'a> {
        let keys = read_keys(ctx);
        let pick = |k: &str| {
            ctx.process_keys.get(k).cloned().or_else(|| keys.get(k).cloned().filter(|v| !v.is_empty())).or_else(|| ctx.fallback_keys.get(k).cloned())
        };
        Api { ctx, base: base.trim_end_matches('/').to_string(), client_key: pick(CLIENT_KEY), management_key: pick(MANAGEMENT_KEY) }
    }

    fn secrets(&self) -> Vec<String> {
        self.client_key.iter().chain(self.management_key.iter()).cloned().collect()
    }

    fn mkey(&self) -> anyhow::Result<&str> {
        self.management_key.as_deref().ok_or_else(|| anyhow!("Нет ключа управления (CLIPROXY_MANAGEMENT_KEY): задайте его в разделе «Ключи»"))
    }

    /// Запрос к управляющему API; ответ — JSON.
    pub async fn mgmt(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        match self.mgmt_status(method, path, body).await? {
            Ok(v) => Ok(v),
            Err((status, msg)) => bail!("CLIProxy ответил {status}: {msg}"),
        }
    }

    /// То же, но ответ с ошибкой — `Err((код, текст))`: можно отличить «нет такого метода».
    pub async fn mgmt_status(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> anyhow::Result<Result<Value, (u16, String)>> {
        let key = self.mkey()?;
        let mut req = self.ctx.http.request(method, format!("{}/v0/management{path}", self.base)).bearer_auth(key).timeout(Duration::from_secs(10));
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.map_err(|e| anyhow!("CLIProxy не отвечает: {}", redact(&e.to_string(), &self.secrets())))?;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        if !status.is_success() {
            let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string)).unwrap_or_else(|| text.chars().take(200).collect());
            return Ok(Err((status.as_u16(), redact(&msg, &self.secrets()))));
        }
        Ok(Ok(serde_json::from_str(&text).unwrap_or(Value::Null)))
    }
}

// ---------- учётки ----------

#[derive(Debug, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub name: String,
    pub provider: String,
    pub label: String,
    pub status: String,
    pub message: Option<String>,
    pub disabled: bool,
    pub unavailable: bool,
    /// `oauth` — файл учётки в auth-dir, `key` — ключ API из конфига.
    pub kind: &'static str,
    /// Свой прокси учётки: адрес с маской пароля (`user:***@host`) или `direct`. `None` — общий.
    pub proxy_url: Option<String>,
    /// Хост и порт своего прокси для чипа, без логина и пароля.
    pub proxy_host: Option<String>,
    /// Адрес провайдера (у ключей API, если задан) — для «Проверить».
    pub base_url: Option<String>,
    /// Путь к файлу учётки (OAuth) — наружу не отдаётся.
    #[serde(skip)]
    pub path: Option<String>,
}

impl Account {
    fn set_proxy(&mut self, raw: Option<&str>) {
        let raw = raw.map(str::trim).filter(|r| !r.is_empty());
        self.proxy_url = raw.map(super::proxy::mask);
        self.proxy_host = raw.and_then(super::proxy::host);
    }
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn parse_accounts(v: &Value) -> Vec<Account> {
    let files = v.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
    files
        .iter()
        .map(|f| {
            let name = s(f, "name").or_else(|| s(f, "id")).unwrap_or_default();
            let mut a = Account {
                provider: s(f, "provider").or_else(|| s(f, "type")).unwrap_or_else(|| "—".into()),
                label: s(f, "email").or_else(|| s(f, "label")).or_else(|| s(f, "account")).unwrap_or_else(|| name.clone()),
                status: s(f, "status").unwrap_or_else(|| "—".into()),
                message: s(f, "status_message"),
                disabled: f.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                unavailable: f.get("unavailable").and_then(Value::as_bool).unwrap_or(false),
                kind: "oauth",
                path: s(f, "path"),
                name,
                ..Default::default()
            };
            a.set_proxy(f.get("proxy_url").and_then(Value::as_str));
            a
        })
        .collect()
}

/// Содержимое файла учётки: с диска по `path` из списка, иначе через `/auth-files/download`.
/// Поле `proxy_url` CLIProxy читает отсюда (`internal/watcher/synthesizer/file.go`), а в списке
/// `/auth-files` его нет.
async fn oauth_file(api: &Api<'_>, a: &Account) -> Option<Value> {
    if let Some(v) = a.path.as_deref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()) {
        return Some(v);
    }
    if !a.name.ends_with(".json") || a.name.contains('/') {
        return None;
    }
    api.mgmt(reqwest::Method::GET, &format!("/auth-files/download?name={}", crate::util::encode_uri_component(&a.name)), None).await.ok()
}

/// Учётки OAuth (файлы) и ключи API из конфига — с их прокси.
pub async fn accounts(api: &Api<'_>) -> anyhow::Result<Vec<Account>> {
    let mut out = parse_accounts(&api.mgmt(reqwest::Method::GET, "/auth-files", None).await?);
    for a in out.iter_mut() {
        if let Some(f) = oauth_file(api, a).await {
            a.set_proxy(f.get("proxy_url").and_then(Value::as_str));
        }
    }
    out.extend(key_entries(api).await.into_iter().map(|k| k.account));
    Ok(out)
}

// ---------- ключи API из конфига (claude-api-key, codex-api-key, …, openai-compatibility) ----------

/// Списки ключей управляющего API: (тип для имени, путь метода и ключ ответа).
const KEY_LISTS: [(&str, &str); 4] = [("claude", "claude-api-key"), ("codex", "codex-api-key"), ("gemini", "gemini-api-key"), ("vertex", "vertex-api-key")];

#[derive(Debug, PartialEq)]
pub enum KeyAt {
    /// Элемент списка `/<list>` под номером.
    List { list: &'static str, index: usize },
    /// Ключ `api-key-entries[index]` провайдера openai-compatibility.
    Compat { provider: String, index: usize },
}

#[derive(Debug)]
pub struct KeyEntry {
    pub account: Account,
    /// Прокси как в конфиге (с паролем) — только для записи, наружу не уходит.
    pub raw_proxy: String,
    pub at: KeyAt,
}

fn key_label(key: &str, base: Option<&str>) -> String {
    let n = key.chars().count();
    let tail: String = if n >= 8 { key.chars().skip(n - 4).collect() } else { String::new() };
    let mut out = if tail.is_empty() { "ключ API".to_string() } else { format!("ключ …{tail}") };
    if let Some(h) = base.and_then(|b| reqwest::Url::parse(b).ok()).and_then(|u| u.host_str().map(str::to_string)) {
        out.push_str(" · ");
        out.push_str(&h);
    }
    out
}

fn key_entry(name: String, provider: &str, e: &Value, base: Option<String>, disabled: bool, at: KeyAt) -> KeyEntry {
    let raw_proxy = s(e, "proxy-url").unwrap_or_default();
    let mut account = Account {
        label: key_label(&s(e, "api-key").unwrap_or_default(), base.as_deref()),
        name,
        provider: provider.to_string(),
        status: if disabled { "disabled".into() } else { "ключ API".into() },
        disabled,
        kind: "key",
        base_url: base,
        ..Default::default()
    };
    account.set_proxy(Some(&raw_proxy));
    KeyEntry { account, raw_proxy, at }
}

pub fn parse_key_list(kind: &str, list: &'static str, v: &Value) -> Vec<KeyEntry> {
    v.get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, e)| {
            // Ключ с `prefix` (APIKeyFan внутри `claude-api-key`) — свой маршрут `<prefix>/…`, не
            // учётка подписки: показываем под префиксом. Имя `key:<kind>:<i>` — адрес для правки.
            let prefix = s(e, "prefix").map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
            key_entry(format!("key:{kind}:{i}"), prefix.as_deref().unwrap_or(kind), e, s(e, "base-url"), false, KeyAt::List { list, index: i })
        })
        .collect()
}

pub fn parse_compat_keys(v: &Value) -> Vec<KeyEntry> {
    let mut out = vec![];
    for p in compat_list(v) {
        let Some(provider) = s(&p, "name") else { continue };
        let disabled = p.get("disabled").and_then(Value::as_bool).unwrap_or(false);
        for (i, e) in p.get("api-key-entries").and_then(Value::as_array).into_iter().flatten().enumerate() {
            out.push(key_entry(format!("key:openai:{provider}:{i}"), &provider, e, s(&p, "base-url"), disabled, KeyAt::Compat { provider: provider.clone(), index: i }));
        }
    }
    out
}

/// Все ключи API. Списка, которого нет в этой версии CLIProxy, просто нет в ответе.
pub async fn key_entries(api: &Api<'_>) -> Vec<KeyEntry> {
    let mut out = vec![];
    for (kind, list) in KEY_LISTS {
        if let Ok(v) = api.mgmt(reqwest::Method::GET, &format!("/{list}"), None).await {
            out.extend(parse_key_list(kind, list, &v));
        }
    }
    if let Ok(v) = api.mgmt(reqwest::Method::GET, "/openai-compatibility", None).await {
        out.extend(parse_compat_keys(&v));
    }
    out
}

// ---------- прокси учётки ----------

/// Сохранённый прокси учётки: что видно в списке и откуда читать для «Проверить».
pub struct AccountProxy {
    pub account: Account,
    /// Значение с паролем (пусто — общий прокси).
    pub raw: String,
    /// Где лежит ключ API (у учёток OAuth — `None`).
    pub at: Option<KeyAt>,
}

/// Найти учётку по имени из списка (`claude-a.json` или `key:claude:0`) с её прокси.
pub async fn account_proxy(api: &Api<'_>, name: &str) -> anyhow::Result<AccountProxy> {
    if name.starts_with("key:") {
        let e = key_entries(api).await.into_iter().find(|e| e.account.name == name).ok_or_else(|| anyhow!("Ключ API «{name}» не найден — обновите список"))?;
        return Ok(AccountProxy { account: e.account, raw: e.raw_proxy, at: Some(e.at) });
    }
    if name.contains('/') || name.contains("..") {
        bail!("Плохое имя учётки");
    }
    let account = parse_accounts(&api.mgmt(reqwest::Method::GET, "/auth-files", None).await?).into_iter().find(|a| a.name == name).ok_or_else(|| anyhow!("Учётка «{name}» не найдена — обновите список"))?;
    let raw = oauth_file(api, &account).await.and_then(|f| s(&f, "proxy_url")).unwrap_or_default();
    Ok(AccountProxy { account, raw, at: None })
}

/// Записать свой прокси учётки (пусто — общий, `direct` — без прокси) туда, откуда его читает
/// CLIProxy, через управляющий API: он применяет значение сразу и сам сохраняет конфиг с
/// комментариями. Возвращает сохранённое значение с маской пароля.
pub async fn set_account_proxy(api: &Api<'_>, name: &str, input: &str) -> anyhow::Result<Option<String>> {
    let cur = account_proxy(api, name).await?;
    let value = super::proxy::resolve(input, Some(cur.raw.as_str()).filter(|r| !r.is_empty()))?;
    if let Some(at) = cur.at {
        match at {
            KeyAt::List { list, index } => {
                // handlers/management/config_lists.go: PATCH {index, value:{proxy-url}}.
                api.mgmt(reqwest::Method::PATCH, &format!("/{list}"), Some(json!({ "index": index, "value": { "proxy-url": value } }))).await?;
            }
            KeyAt::Compat { provider, index } => {
                let list = compat_list(&api.mgmt(reqwest::Method::GET, "/openai-compatibility", None).await?);
                let p = list.iter().find(|p| s(p, "name").as_deref() == Some(provider.as_str())).ok_or_else(|| anyhow!("Провайдер «{provider}» не найден"))?;
                let mut entries = p.get("api-key-entries").and_then(Value::as_array).cloned().unwrap_or_default();
                let entry = entries.get_mut(index).and_then(Value::as_object_mut).ok_or_else(|| anyhow!("Ключ API «{name}» не найден — обновите список"))?;
                entry.insert("proxy-url".into(), value.clone().into());
                api.mgmt(reqwest::Method::PATCH, "/openai-compatibility", Some(json!({ "name": provider, "value": { "api-key-entries": entries } }))).await?;
            }
        }
    } else {
        // handlers/management/auth_files_fields.go: PATCH /auth-files/fields {name, proxy_url};
        // очистка — пустой строкой (null не сбрасывает прокси в памяти).
        match api.mgmt_status(reqwest::Method::PATCH, "/auth-files/fields", Some(json!({ "name": name, "proxy_url": value }))).await? {
            Ok(_) => {}
            // Старый CLIProxy без этого метода: правим файл, watcher перечитает его сам.
            Err((404 | 405, _)) if cur.account.path.as_deref().is_some_and(|p| std::path::Path::new(p).is_file()) => {
                write_auth_proxy(std::path::Path::new(cur.account.path.as_deref().unwrap_or_default()), &value)?;
            }
            Err((status, msg)) => bail!("CLIProxy ответил {status}: {msg}"),
        }
    }
    let saved = Some(value).filter(|v| !v.is_empty()).map(|v| super::proxy::mask(&v));
    tracing::info!("CLIProxy: прокси учётки {name} — {}", saved.as_deref().unwrap_or("общий из конфига"));
    Ok(saved)
}

/// Записать `proxy_url` в файл учётки атомарно; прежний файл — рядом с суффиксом `.bak`
/// (CLIProxy читает только `*.json`).
pub fn write_auth_proxy(path: &std::path::Path, value: &str) -> anyhow::Result<()> {
    let text = std::fs::read_to_string(path).with_context(|| format!("не прочитать {}", path.display()))?;
    let mut v: Value = serde_json::from_str(&text).context("файл учётки — не JSON")?;
    let obj = v.as_object_mut().ok_or_else(|| anyhow!("файл учётки — не объект JSON"))?;
    if value.is_empty() {
        obj.remove("proxy_url");
    } else {
        obj.insert("proxy_url".into(), value.into());
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let bak = path.with_file_name(format!("{name}.bak"));
    std::fs::copy(path, &bak).context("не сделать копию .bak")?;
    super::core::set_mode(&bak, 0o600)?;
    crate::util::write_atomic_private(path, serde_json::to_string_pretty(&v)? + "\n")?;
    Ok(())
}

pub async fn set_account_disabled(api: &Api<'_>, name: &str, disabled: bool) -> anyhow::Result<()> {
    api.mgmt(reqwest::Method::PATCH, "/auth-files/status", Some(json!({ "name": name, "disabled": disabled }))).await?;
    Ok(())
}

pub async fn delete_account(api: &Api<'_>, name: &str) -> anyhow::Result<()> {
    if name.contains('/') || name.contains("..") {
        bail!("Плохое имя учётки");
    }
    api.mgmt(reqwest::Method::DELETE, &format!("/auth-files?name={}", crate::util::encode_uri_component(name)), None).await?;
    Ok(())
}

// ---------- провайдеры с API-ключами (openai-compatibility) ----------

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub name: String,
    pub base_url: String,
    pub prefix: Option<String>,
    pub disabled: bool,
    /// Сколько ключей задано (сами ключи не отдаются).
    pub keys: usize,
    pub models: Vec<ProviderModel>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Clone, Default)]
pub struct ProviderModel {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Модель изображений: CLIProxy пускает её на `/v1/images/generations` и `/v1/images/edits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<bool>,
    /// Прочие поля модели в конфиге CLIProxy (`thinking` и т.п.): при записи не теряются.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, Value>,
}

impl ProviderModel {
    pub fn new(name: &str, alias: Option<&str>) -> ProviderModel {
        ProviderModel { name: name.into(), alias: alias.map(String::from), ..ProviderModel::default() }
    }

    pub fn is_image(&self) -> bool {
        self.image == Some(true)
    }

    fn parse(m: &Value) -> Option<ProviderModel> {
        let mut extra = m.as_object()?.clone();
        for k in ["name", "alias", "image"] {
            extra.remove(k);
        }
        Some(ProviderModel { name: s(m, "name")?, alias: s(m, "alias"), image: m.get("image").and_then(Value::as_bool), extra })
    }
}

/// Модели из редактора приходят без `image` и прочих полей: они берутся у той же модели в конфиге
/// (по имени). `image: false` — снять флаг (в конфиг не пишется).
fn keep_model_fields(models: &[ProviderModel], old: Option<&Value>) -> Vec<ProviderModel> {
    let old: Vec<ProviderModel> = old.and_then(|p| p.get("models")).and_then(Value::as_array).into_iter().flatten().filter_map(ProviderModel::parse).collect();
    models
        .iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(o) = old.iter().find(|o| o.name == m.name) {
                if m.image.is_none() {
                    m.image = o.image;
                }
                for (k, v) in &o.extra {
                    m.extra.entry(k.clone()).or_insert_with(|| v.clone());
                }
            }
            if m.image == Some(false) {
                m.image = None;
            }
            m
        })
        .collect()
}

fn compat_list(v: &Value) -> Vec<Value> {
    v.get("openai-compatibility").and_then(Value::as_array).cloned().unwrap_or_default()
}

pub fn parse_providers(v: &Value) -> Vec<Provider> {
    compat_list(v)
        .iter()
        .map(|p| Provider {
            name: s(p, "name").unwrap_or_default(),
            base_url: s(p, "base-url").unwrap_or_default(),
            prefix: s(p, "prefix"),
            disabled: p.get("disabled").and_then(Value::as_bool).unwrap_or(false),
            keys: p.get("api-key-entries").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
            models: p
                .get("models")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(ProviderModel::parse).collect())
                .unwrap_or_default(),
        })
        .collect()
}

pub async fn providers(api: &Api<'_>) -> anyhow::Result<Vec<Provider>> {
    Ok(parse_providers(&api.mgmt(reqwest::Method::GET, "/openai-compatibility", None).await?))
}

/// Модели изображений шлюза: id, с которым их зовут на `/v1/images/generations` и
/// `/v1/images/edits` — `<prefix>/<alias или имя>` (`bothub/gpt-image-2.5`). Выключенные провайдеры
/// не входят.
pub fn image_models(providers: &[Provider]) -> Vec<String> {
    providers
        .iter()
        .filter(|p| !p.disabled)
        .flat_map(|p| {
            p.models.iter().filter(|m| m.is_image()).map(move |m| {
                let id = m.alias.as_deref().unwrap_or(&m.name);
                match p.prefix.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
                    Some(prefix) => format!("{prefix}/{id}"),
                    None => id.to_string(),
                }
            })
        })
        .collect()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEdit {
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub disabled: Option<bool>,
    /// Новый ключ (пусто — оставить прежние).
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub models: Option<Vec<ProviderModel>>,
}

/// Добавить или изменить провайдера. Ключ пишется, только если передан.
pub async fn save_provider(api: &Api<'_>, e: &ProviderEdit) -> anyhow::Result<()> {
    let name = e.name.trim();
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) {
        bail!("Имя провайдера — буквы, цифры, - _ .");
    }
    let base = e.base_url.trim();
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        bail!("Адрес провайдера — http(s)://…");
    }
    let key = e.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
    let list = compat_list(&api.mgmt(reqwest::Method::GET, "/openai-compatibility", None).await?);
    let old = list.iter().find(|p| p.get("name").and_then(Value::as_str) == Some(name));
    let exists = old.is_some();
    let mut value = json!({ "base-url": base, "prefix": e.prefix.clone().unwrap_or_default() });
    if let Some(d) = e.disabled {
        value["disabled"] = d.into();
    }
    if let Some(m) = &e.models {
        value["models"] = serde_json::to_value(keep_model_fields(m, old))?;
    }
    if let Some(k) = key {
        value["api-key-entries"] = json!([{ "api-key": k }]);
    }
    if exists {
        api.mgmt(reqwest::Method::PATCH, "/openai-compatibility", Some(json!({ "name": name, "value": value }))).await?;
    } else {
        if key.is_none() {
            bail!("У нового провайдера нужен ключ API");
        }
        value["name"] = name.into();
        if value.get("models").is_none() {
            value["models"] = json!([]);
        }
        let mut all = list;
        all.push(value);
        api.mgmt(reqwest::Method::PUT, "/openai-compatibility", Some(Value::Array(all))).await?;
    }
    Ok(())
}

pub async fn delete_provider(api: &Api<'_>, name: &str) -> anyhow::Result<()> {
    api.mgmt(reqwest::Method::DELETE, &format!("/openai-compatibility?name={}", crate::util::encode_uri_component(name)), None).await?;
    Ok(())
}

// ---------- модели ----------

#[derive(Debug, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModelGroups {
    pub groups: BTreeMap<String, Vec<String>>,
    pub total: usize,
}

pub fn group_models(v: &Value) -> ModelGroups {
    let mut out = ModelGroups::default();
    for m in v.get("data").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = s(m, "id") else { continue };
        // Модели маршрута с префиксом (`apikey-fan/claude-opus-5-5` отдаётся с `owned_by: claude`) —
        // своя группа, а не строка внутри провайдера, у которого заведена учётка.
        let owner = crate::models::route_of(&id).map(String::from).or_else(|| s(m, "owned_by")).unwrap_or_else(|| "другие".into());
        out.groups.entry(owner).or_default().push(id);
        out.total += 1;
    }
    for g in out.groups.values_mut() {
        g.sort();
    }
    out
}

pub async fn models(api: &Api<'_>) -> anyhow::Result<ModelGroups> {
    let key = api.client_key.as_deref().ok_or_else(|| anyhow!("Нет клиентского ключа (CLIPROXY_CLIENT_KEY)"))?;
    let res = api.ctx.http.get(format!("{}/v1/models", api.base)).bearer_auth(key).timeout(Duration::from_secs(10)).send().await.map_err(|e| anyhow!("CLIProxy не отвечает: {e}"))?;
    if !res.status().is_success() {
        bail!("/v1/models ответил {}", res.status().as_u16());
    }
    Ok(group_models(&res.json().await.context("ответ /v1/models не JSON")?))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTest {
    pub model: String,
    pub ok: bool,
    pub ms: u64,
    pub status: Option<u16>,
    pub reply: Option<String>,
    pub error: Option<String>,
}

/// Один крошечный запрос к модели: задержка и ошибка.
pub async fn test_model(api: &Api<'_>, model: &str) -> anyhow::Result<ModelTest> {
    let key = api.client_key.as_deref().ok_or_else(|| anyhow!("Нет клиентского ключа (CLIPROXY_CLIENT_KEY)"))?;
    let body = json!({ "model": model, "max_tokens": 8, "stream": false, "messages": [{ "role": "user", "content": "Reply with: ok" }] });
    let t0 = Instant::now();
    let res = api.ctx.http.post(format!("{}/v1/chat/completions", api.base)).bearer_auth(key).json(&body).timeout(Duration::from_secs(90)).send().await;
    let ms = t0.elapsed().as_millis() as u64;
    let secrets = api.secrets();
    Ok(match res {
        Err(e) => ModelTest { model: model.into(), ok: false, ms, status: None, reply: None, error: Some(redact(&e.to_string(), &secrets)) },
        Ok(r) => {
            let status = r.status();
            let text = r.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if status.is_success() {
                let reply = v.pointer("/choices/0/message/content").and_then(Value::as_str).map(|s| s.chars().take(80).collect());
                ModelTest { model: model.into(), ok: true, ms, status: Some(status.as_u16()), reply, error: None }
            } else {
                let msg = v.pointer("/error/message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| text.chars().take(300).collect());
                ModelTest { model: model.into(), ok: false, ms, status: Some(status.as_u16()), reply: None, error: Some(redact(&msg, &secrets)) }
            }
        }
    })
}

/// Хвост журнала через управляющий API (если прокси пишет журнал в файл).
pub async fn log_lines(api: &Api<'_>, limit: usize) -> anyhow::Result<Vec<String>> {
    let v = api.mgmt(reqwest::Method::GET, &format!("/logs?limit={limit}"), None).await?;
    Ok(v.get("lines").and_then(Value::as_array).map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_string)).collect()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mgmt_payloads() {
        let acc = parse_accounts(&json!({"files": [
            {"id": "claude-a.json", "name": "claude-a.json", "provider": "claude", "email": "a@x", "status": "active", "disabled": false},
            {"name": "codex-b.json", "type": "codex", "status": "error", "status_message": "expired", "unavailable": true}
        ]}));
        assert_eq!(acc[0].label, "a@x");
        assert_eq!(acc[1].provider, "codex");
        assert!(acc[1].unavailable);
        let p = parse_providers(&json!({"openai-compatibility": [
            {"name": "bothub", "base-url": "https://b/v1", "api-key-entries": [{"api-key": "sk-secret"}], "models": [{"name": "gpt-5", "alias": "g5"}]}
        ]}));
        assert_eq!(p[0].keys, 1);
        assert!(!serde_json::to_string(&p).unwrap().contains("sk-secret"));
        let g = group_models(&json!({"data": [{"id": "b", "owned_by": "anthropic"}, {"id": "a", "owned_by": "anthropic"}, {"id": "c"}]}));
        assert_eq!(g.groups["anthropic"], vec!["a", "b"]);
        assert_eq!(g.total, 3);
    }

    /// Ключ с `prefix` внутри `claude-api-key` (APIKeyFan) — своя группа и в учётках, и в моделях.
    #[test]
    fn prefixed_key_is_its_own_group() {
        let keys = parse_key_list("claude", "claude-api-key", &json!({"claude-api-key": [{"api-key": "sk-ant-1234567"}, {"api-key": "sk-fan-1234567", "prefix": "apikey-fan"}]}));
        assert_eq!((keys[0].account.provider.as_str(), keys[1].account.provider.as_str()), ("claude", "apikey-fan"));
        assert_eq!(keys[1].account.name, "key:claude:1");
        let g = group_models(&json!({"data": [{"id": "claude-opus-5-5", "owned_by": "claude"}, {"id": "apikey-fan/claude-opus-5-5", "owned_by": "claude"}]}));
        assert_eq!((g.groups["claude"].clone(), g.groups["apikey-fan"].clone()), (vec!["claude-opus-5-5".to_string()], vec!["apikey-fan/claude-opus-5-5".to_string()]));
    }

    #[test]
    fn provider_models_keep_image_and_other_fields() {
        let old = json!({"name": "bothub", "models": [
            {"name": "gpt-image-2.5", "alias": "gpt-image-2.5", "image": true},
            {"name": "glm-5.3", "alias": "glm-5.3", "thinking": {"levels": ["high"]}},
            {"name": "seedream-4.5", "image": true}
        ]});
        let parsed: Vec<ProviderModel> = old["models"].as_array().unwrap().iter().filter_map(ProviderModel::parse).collect();
        assert!(parsed[0].is_image() && !parsed[1].is_image());
        assert_eq!(parsed[1].extra["thinking"], json!({"levels": ["high"]}));
        // Редактор шлёт только name/alias (и image, если отмечено): прочее берётся из конфига.
        let from_editor = vec![ProviderModel::new("gpt-image-2.5", Some("gpt-image-2.5")), ProviderModel::new("glm-5.3", Some("glm-5.3")), ProviderModel { image: Some(false), ..ProviderModel::new("seedream-4.5", None) }];
        let kept = keep_model_fields(&from_editor, Some(&old));
        let v = serde_json::to_value(&kept).unwrap();
        assert_eq!(v, json!([
            {"name": "gpt-image-2.5", "alias": "gpt-image-2.5", "image": true},
            {"name": "glm-5.3", "alias": "glm-5.3", "thinking": {"levels": ["high"]}},
            {"name": "seedream-4.5"}
        ]), "image: false снимает флаг");
        // Id моделей изображений шлюза: префикс и alias; выключенный провайдер не входит.
        let providers = parse_providers(&json!({"openai-compatibility": [
            {"name": "bothub", "prefix": "bothub", "models": [{"name": "gpt-image-2.5", "alias": "gpt-image-2.5", "image": true}, {"name": "glm-5.3"}, {"name": "x-image", "alias": "pic", "image": true}]},
            {"name": "plain", "models": [{"name": "img-1", "image": true}]},
            {"name": "off", "prefix": "off", "disabled": true, "models": [{"name": "img-2", "image": true}]}
        ]}));
        assert_eq!(image_models(&providers), ["bothub/gpt-image-2.5", "bothub/pic", "img-1"]);
    }
}
