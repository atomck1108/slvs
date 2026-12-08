use super::ModelEntry;

/// Семейство модели: сначала по id (Antigravity отдаёт и Claude, и Gemini), потом по `owned_by`
/// и провайдеру учётки.
pub fn provider_of(id: &str, owned_by: Option<&str>, account_provider: Option<&str>) -> &'static str {
    let id = id.to_ascii_lowercase();
    // Префикс маршрута у плагинов CLIProxy («cursor/gpt-5», «bothub/claude-…») — это отдельный
    // провайдер со своей учёткой: группируем по нему, а не по семейству модели за ним.
    match id.split_once('/') {
        Some(("cursor", _)) => return "cursor",
        Some(("bothub", _)) => return "bothub",
        // Ключ APIKeyFan заведён учёткой внутри провайдера `claude`, но шлюз называет его модели
        // только с префиксом: это отдельный маршрут, а не подписка Claude.
        Some(("apikey-fan", _)) => return "apikey-fan",
        _ => {}
    }
    // Провайдер `bothub` без префикса (заведён прежней сборкой «Подключить»): CLIProxy отдаёт его
    // модели голыми (`gpt-5`), но с `owned_by: bothub` — это всё равно Bothub, не учётка OpenAI.
    if owned_by.is_some_and(|o| o.eq_ignore_ascii_case("bothub")) {
        return "bothub";
    }
    let id = id.rsplit('/').next().unwrap_or(&id);
    if let Some((_, family)) = BY_ID.iter().find(|(prefix, _)| id.starts_with(prefix)) {
        return family;
    }
    [owned_by, account_provider].into_iter().flatten().find_map(|owner| owner_family(&owner.to_ascii_lowercase())).unwrap_or("other")
}

/// Семейство по началу id модели (после префикса маршрута).
const BY_ID: [(&str, &str); 16] = [
    ("claude", "claude"),
    ("opus", "claude"),
    ("sonnet", "claude"),
    ("haiku", "claude"),
    ("gpt", "openai"),
    ("codex", "openai"),
    ("o1", "openai"),
    ("o3", "openai"),
    ("o4", "openai"),
    ("chatgpt", "openai"),
    ("gemini", "gemini"),
    ("gemma", "gemini"),
    ("qwen", "qwen"),
    ("grok", "grok"),
    ("kimi", "kimi"),
    ("moonshot", "kimi"),
];

/// Семейство по `owned_by` или провайдеру учётки (в нижнем регистре).
fn owner_family(owner: &str) -> Option<&'static str> {
    Some(match owner {
        "anthropic" | "claude" => "claude",
        "openai" | "codex" => "openai",
        "google" | "gemini" | "gemini-cli" | "vertex" | "aistudio" => "gemini",
        "qwen" | "alibaba" => "qwen",
        "xai" | "grok" => "grok",
        "kimi" | "moonshot" => "kimi",
        _ => return None,
    })
}

/// Подпись семейства или маршрута: как `PROVIDERS` в `web/src/components/ModelPicker.tsx`.
fn group_label(group: &str) -> &'static str {
    match group {
        "claude" => "Claude",
        "openai" => "OpenAI",
        "gemini" => "Gemini",
        "cursor" => "Cursor",
        "bothub" => "Bothub",
        "apikey-fan" => "APIKey Fan",
        "qwen" => "Qwen",
        "grok" => "Grok",
        "kimi" => "Kimi",
        _ => "Агент",
    }
}

/// Маршрут (кто платит) — префикс плагина CLIProxy: `cursor` (квота Cursor), `bothub` (оплата по
/// факту). `None` — без маршрута: учётка самого провайдера модели в CLIProxy.
pub fn route_of(id: &str) -> Option<&'static str> {
    match provider_of(id, None, None) {
        "cursor" => Some("cursor"),
        "bothub" => Some("bothub"),
        "apikey-fan" => Some("apikey-fan"),
        _ => None,
    }
}

/// Семейство модели (что это за модель — для подписей и значков), без маршрута:
/// `bothub/claude-…` и `cursor/claude-…` — `claude`.
pub fn family_of(id: &str) -> &'static str {
    let lower = id.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    provider_of(tail, None, None)
}

/// Ход этой модели платится подпиской Claude — общая проверка с чатами (`desk_claude::model_env`).
pub use desk_claude::model_env::is_claude_subscription;

/// Кто отвечает в сессии — для шапок и уведомлений: «Claude», «OpenAI», «Cursor»…; у модели через
/// маршрут — семейство и маршрут: «Claude · Bothub», «Claude · Cursor». Без модели (по умолчанию
/// Claude Code) — «Claude»; неизвестное семейство — «Агент» («Bothub» у неизвестной модели BotHub).
pub fn agent_label(model: Option<&str>) -> String {
    let Some(model) = model.map(str::trim).filter(|m| !m.is_empty() && *m != "default") else { return "Claude".into() };
    let family = family_of(model);
    match route_of(model) {
        Some(route) if family != "other" && family != route => format!("{} · {}", group_label(family), group_label(route)),
        Some(route) => group_label(route).into(),
        None => group_label(provider_of(model, None, None)).into(),
    }
}

/// Порядок групп в списке выбора моделей: маршрут BotHub идёт раньше Cursor (решение владельца),
/// ключ APIKeyFan — сразу после подписки Claude, рядом со своим семейством.
const ORDER: [&str; 10] = ["claude", "apikey-fan", "openai", "gemini", "bothub", "cursor", "qwen", "grok", "kimi", "other"];

pub(super) fn sort_models(models: &mut [ModelEntry]) {
    let rank = |p: &str| ORDER.iter().position(|o| *o == p).unwrap_or(ORDER.len());
    models.sort_by(|a, b| rank(&a.provider).cmp(&rank(&b.provider)).then_with(|| a.id.cmp(&b.id)));
}
