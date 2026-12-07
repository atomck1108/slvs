//! Окружение процесса `claude` под модель: слоты Claude Code для модели не из подписки Claude.
//!
//! Claude Code сам выбирает модели для фоновых вызовов (заголовки, сжатие — класс Haiku), для
//! алиасов `opus`/`sonnet`/`haiku`/`fable` и для субагентов — это модели Claude, то есть подписка.
//! У сессии на `bothub/…`, `cursor/…`, gpt, gemini такие вызовы ушли бы в подписку (а при остановке
//! Claude на 95 % — падали бы). Поэтому модели не из подписки получает и каждый слот. Слоты читаются
//! один раз при запуске процесса: `set_model` посреди сессии их не меняет.
//! Общая логика для чатов панели (`session.rs`) и агентов agtx (`desk-server/src/task_models.rs`).

/// Слоты Claude Code, которые получают модель не Claude: алиасы `opus`/`sonnet`/`haiku`/`fable`
/// (их просят субагенты и `/model`), фоновые вызовы (заголовки, сжатие) и субагенты.
pub const SLOT_VARS: [&str; 6] = [
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_FABLE_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "CLAUDE_CODE_SUBAGENT_MODEL",
];

/// Начала id моделей Claude (как семейство `claude` в `desk-server/src/models/provider.rs::provider_of`) и
/// алиас `fable` Claude Code.
const CLAUDE_ID_PREFIXES: [&str; 5] = ["claude", "opus", "sonnet", "haiku", "fable"];

/// Ход этой модели платится подпиской Claude (учётки Claude OAuth в CLIProxy) — только такие
/// модели останавливаются на 95 %. `None` и алиасы Claude Code (`default`, `opusplan`) — подписка.
/// Модель с любым префиксом маршрута (`bothub/claude-…` — BotHub по факту, `cursor/claude-…` —
/// квота Cursor, `anthropic/claude-…` — id, которым отвечает BotHub) идёт мимо подписки, хоть это и Claude.
pub fn is_claude_subscription(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) else { return true };
    let m = m.to_ascii_lowercase();
    if m == "default" || m == "opusplan" {
        return true;
    }
    !m.contains('/') && CLAUDE_ID_PREFIXES.iter().any(|p| m.starts_with(p))
}

/// Слоты с этой моделью: только у модели не из подписки (у Claude Code сам выбирает Haiku и т. п.).
pub fn slot_env(model: &str) -> Vec<(String, String)> {
    if is_claude_subscription(Some(model)) {
        return vec![];
    }
    SLOT_VARS.iter().map(|k| (k.to_string(), model.to_string())).collect()
}

/// Дописывает слоты модели в окружение процесса. Слот, уже заданный в окружении (владелец сам
/// выставил его панели), не трогается. Возвращает имена дописанных слотов.
pub fn apply_slot_env(env: &mut Vec<(String, String)>, model: Option<&str>) -> Vec<&'static str> {
    let Some(model) = model.map(str::trim).filter(|m| !is_claude_subscription(Some(m))) else { return vec![] };
    let mut set = Vec::new();
    for k in SLOT_VARS {
        if !env.iter().any(|(name, _)| name == k) {
            env.push((k.to_string(), model.to_string()));
            set.push(k);
        }
    }
    set
}

/// Модель «по умолчанию» (без `--model`) для процессов панели. Через CLIProxy (`ANTHROPIC_BASE_URL` +
/// `ANTHROPIC_AUTH_TOKEN`) Claude Code считает себя клиентом API и берёт Sonnet, а в терминале с
/// подпиской Max тот же `claude` без `--model` работает на Opus. Чтобы «Модель: авто» в панели была не
/// слабее терминала, по умолчанию просим `opus` (алиас: CLI сам берёт новейший Opus).
pub const DEFAULT_MODEL_ALIAS: &str = "opus";

/// `ANTHROPIC_MODEL` для сессии без выбранной модели: модель Claude Code по умолчанию — Opus, как в
/// терминале с подпиской. Заданное владельцем в окружении не трогается. `true` — дописано.
pub fn apply_default_model(env: &mut Vec<(String, String)>, model: Option<&str>) -> bool {
    if model.map(str::trim).is_some_and(|m| !m.is_empty()) || env.iter().any(|(k, _)| k == "ANTHROPIC_MODEL") {
        return false;
    }
    env.push(("ANTHROPIC_MODEL".to_string(), DEFAULT_MODEL_ALIAS.to_string()));
    true
}

/// Смена модели на ходу переходит границу «подписка Claude ↔ другая модель»: фоновые вызовы и
/// субагенты запущенного процесса остаются на прежней стороне (окружение не меняется).
pub fn crosses_subscription(from: Option<&str>, to: Option<&str>) -> bool {
    is_claude_subscription(from) != is_claude_subscription(to)
}

/// Слот алиаса Claude Code, через который CLI разрешает модель `model` (`opus` →
/// `ANTHROPIC_DEFAULT_OPUS_MODEL`); `None` — не алиас (полный id) или `default`.
pub fn alias_slot(model: Option<&str>) -> Option<&'static str> {
    let m = model.map(str::trim)?.to_ascii_lowercase();
    let base = m.split('[').next().unwrap_or(&m);
    match base {
        "opus" | "opusplan" => Some("ANTHROPIC_DEFAULT_OPUS_MODEL"),
        "sonnet" => Some("ANTHROPIC_DEFAULT_SONNET_MODEL"),
        "haiku" => Some("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
        "fable" => Some("ANTHROPIC_DEFAULT_FABLE_MODEL"),
        _ => None,
    }
}

/// Куда CLI на самом деле отправит основную модель `model` с окружением `env`: алиас подписки,
/// чей слот указывает на модель не из подписки (`--model opus` + `ANTHROPIC_DEFAULT_OPUS_MODEL=cursor/…`),
/// уйдёт на `cursor/…`. `Some(модель слота)` — основную модель перебивает слот.
pub fn main_remap(env: &[(String, String)], model: Option<&str>) -> Option<String> {
    let slot = alias_slot(model)?;
    env.iter()
        .find(|(k, _)| k == slot)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty() && !is_claude_subscription(Some(v)))
}

/// Убрать из окружения слот, который перебил бы основную модель (см. [`main_remap`]): модель сессии
/// — то, что выбрано, а не то, что оставил слот. Возвращает убранную пару.
pub fn unpin_main_slot(env: &mut Vec<(String, String)>, model: Option<&str>) -> Option<(String, String)> {
    main_remap(env, model)?;
    let slot = alias_slot(model)?;
    let i = env.iter().position(|(k, _)| k == slot)?;
    Some(env.remove(i))
}

/// Смену модели запущенного процесса нельзя сделать `set_model`: процесс запущен с моделью
/// `launch` (по ней выставлены слоты), а `to` — по другую сторону границы подписки. Алиас
/// подписки в таком процессе ещё и разрешился бы слотом в модель запуска.
pub fn needs_restart(launch: Option<&str>, to: Option<&str>) -> bool {
    crosses_subscription(launch, to)
}

/// Переменные модели в окружении (имя=значение) для журнала сессии — без секретов.
pub fn model_vars(env: &[(String, String)]) -> String {
    let mut v: Vec<String> = env
        .iter()
        .filter(|(k, _)| k == "ANTHROPIC_MODEL" || SLOT_VARS.contains(&k.as_str()))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    v.sort();
    if v.is_empty() {
        "—".into()
    } else {
        v.join(" ")
    }
}

/// Строка в чат при такой смене.
pub const SWITCH_NOTICE: &str =
    "Модель сменилась между подпиской Claude и другой: фоновые вызовы CLI останутся на прежней модели до перезапуска сессии.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_is_route_not_family() {
        for m in [None, Some(""), Some("claude-sonnet-4-5"), Some("claude-fable-5-2"), Some("opus"), Some("sonnet"), Some("fable"), Some("default"), Some("opusplan")] {
            assert!(is_claude_subscription(m), "{m:?}");
        }
        for m in ["bothub/claude-sonnet-4-5", "cursor/claude-4.5-sonnet", "anthropic/claude-sonnet-4.5", "gpt-5", "gemini-3-pro", "bothub/deepseek-v4"] {
            assert!(!is_claude_subscription(Some(m)), "{m}");
        }
    }

    #[test]
    fn slots_for_non_subscription_only() {
        let base = vec![("PATH".to_string(), "/bin".to_string())];
        for m in [None, Some("opus"), Some("claude-opus-5-5"), Some("default")] {
            let mut env = base.clone();
            assert!(apply_slot_env(&mut env, m).is_empty(), "{m:?}");
            assert_eq!(env, base);
        }
        for m in ["bothub/claude-opus-5.5", "cursor/gpt-5", "gpt-5", "gemini-3-pro"] {
            let mut env = base.clone();
            assert_eq!(apply_slot_env(&mut env, Some(m)), SLOT_VARS.to_vec(), "{m}");
            for k in SLOT_VARS {
                assert!(env.iter().any(|(n, v)| n == k && v == m), "{m}: {k}");
            }
            assert_eq!(slot_env(m).len(), SLOT_VARS.len());
        }
        assert!(slot_env("sonnet").is_empty());
    }

    #[test]
    fn default_model_is_opus_unless_chosen_or_set() {
        let mut env = vec![];
        assert!(apply_default_model(&mut env, None));
        assert_eq!(env, vec![("ANTHROPIC_MODEL".to_string(), "opus".to_string())]);
        let mut env = vec![];
        assert!(!apply_default_model(&mut env, Some("sonnet")));
        assert!(env.is_empty());
        let mut env = vec![("ANTHROPIC_MODEL".to_string(), "owner".to_string())];
        assert!(!apply_default_model(&mut env, Some(" ").filter(|m| !m.trim().is_empty())));
        assert_eq!(env.len(), 1);
        let mut env = vec![];
        assert!(apply_default_model(&mut env, Some("  ")));
    }

    #[test]
    fn alias_with_slot_remaps_main_model() {
        let env = vec![("ANTHROPIC_DEFAULT_OPUS_MODEL".to_string(), "cursor/claude-4.5-sonnet".to_string())];
        assert_eq!(main_remap(&env, Some("opus")).as_deref(), Some("cursor/claude-4.5-sonnet"));
        assert_eq!(main_remap(&env, Some("claude-opus-5-5")), None);
        assert_eq!(main_remap(&env, Some("sonnet")), None);
        let pinned = vec![("ANTHROPIC_DEFAULT_OPUS_MODEL".to_string(), "claude-opus-5-5".to_string())];
        assert_eq!(main_remap(&pinned, Some("opus")), None);
        let mut env2 = env.clone();
        assert!(unpin_main_slot(&mut env2, Some("opus")).is_some() && env2.is_empty());
        // Процесс на cursor/… со слотами: `set_model opus` ушёл бы в Cursor — нужен перезапуск.
        let mut spawned = vec![];
        apply_slot_env(&mut spawned, Some("cursor/gpt-5"));
        assert_eq!(main_remap(&spawned, Some("opus")).as_deref(), Some("cursor/gpt-5"));
        assert!(needs_restart(Some("cursor/gpt-5"), Some("opus")));
        assert!(!needs_restart(Some("opus"), Some("claude-sonnet-4-5")));
        assert!(model_vars(&spawned).contains("ANTHROPIC_DEFAULT_OPUS_MODEL=cursor/gpt-5"));
    }

}
