//! Окружение процесса `claude`: откуда оно берётся (`EnvSource`) и переменные, которые панель добавляет всегда.

use super::*;

/// Сколько CLI ждёт байтов потока ответа, прежде чем повторить запрос (`CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS`).
/// Раньше было 2 минуты, но долгое рассуждение модели (особенно не Claude через перевод CLIProxy, где
/// пинги потока не доходят) молчит дольше — CLI обрывал его и начинал ход заново. 5 минут — как у
/// Claude Code для прокси по умолчанию; зависший провайдер ловит ещё и `claude_stop`/исчерпание.
/// Задано в окружении — не трогаем.
pub const STREAM_IDLE_MS: &str = "300000";

/// Фоновый трафик и телеметрия CLI в Anthropic выключены у всех процессов панели: модель может быть
/// `bothub/…` или `cursor/…`, а сессия — перейти с подписки Claude на другую модель на ходу (env читается
/// только при старте). Лимиты Claude и список моделей панель берёт у CLIProxy, не из этого трафика.
/// Значение, заданное в окружении самой панели, не трогаем.
pub const PRIVACY_ENV: [(&str, &str); 3] =
    [("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"), ("DISABLE_TELEMETRY", "1"), ("DISABLE_ERROR_REPORTING", "1")];

/// Откуда процесс `claude` берёт окружение.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvSource {
    /// Как в TS: окружение панели, но учётка — CLIProxy (`~/.cli-proxy-api/keys.env`), `ANTHROPIC_API_KEY` выкинут.
    CliProxy,
    /// Окружение панели как есть (вход в Claude Code из `~/.claude`).
    Inherit,
    /// Окружение панели, а учётка — заданный прокси (`ANTHROPIC_BASE_URL` + `ANTHROPIC_AUTH_TOKEN`).
    Proxy { base_url: String, auth_token: String },
    /// Ровно это окружение (тесты).
    Fixed(Vec<(String, String)>),
}

impl EnvSource {
    pub fn resolve(&self) -> anyhow::Result<Vec<(String, String)>> {
        let mut env = match self {
            EnvSource::CliProxy => crate::cliproxy::claude_process_env()?,
            EnvSource::Proxy { base_url, auth_token } => crate::cliproxy::proxy_env(
                std::env::vars(),
                &crate::cliproxy::CliproxyTarget {
                    base_url: base_url.trim_end_matches('/').to_string(),
                    token: auth_token.clone(),
                    keys_file: PathBuf::new(),
                },
            ),
            EnvSource::Inherit => std::env::vars().collect(),
            EnvSource::Fixed(v) => v.clone(),
        };
        // Из меню KDE/AppImage: без библиотек AppImage, PATH и ключи — как в терминале (`shell_env.rs`).
        if !matches!(self, EnvSource::Fixed(_)) {
            env = crate::shell_env::process_child_env(env);
        }
        // Как SDK: точка входа sdk-ts, события session_state_changed, без NODE_OPTIONS и DEBUG.
        env.retain(|(k, _)| k != "NODE_OPTIONS" && k != "DEBUG");
        if !env.iter().any(|(k, _)| k == "CLAUDE_CODE_ENTRYPOINT") {
            env.push(("CLAUDE_CODE_ENTRYPOINT".into(), "sdk-ts".into()));
        }
        if !env.iter().any(|(k, _)| k.eq_ignore_ascii_case("CLAUDE_CODE_SDK_READS_SESSION_STATE")) {
            env.push(("CLAUDE_CODE_SDK_READS_SESSION_STATE".into(), "1".into()));
        }
        if !env.iter().any(|(k, _)| k == "CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS") {
            env.push(("CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS".into(), STREAM_IDLE_MS.into()));
        }
        add_privacy_env(&mut env);
        Ok(env)
    }
}

/// Добавляет [`PRIVACY_ENV`], не перетирая уже заданные значения.
pub fn add_privacy_env(env: &mut Vec<(String, String)>) {
    for (k, v) in PRIVACY_ENV {
        if !env.iter().any(|(ek, _)| ek == k) {
            env.push((k.into(), v.into()));
        }
    }
}

#[cfg(test)]
mod privacy_env_tests {
    use super::*;

    fn get<'a>(env: &'a [(String, String)], k: &str) -> Option<&'a str> {
        env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn adds_privacy_vars_and_keeps_user_values() {
        let mut env = vec![("DISABLE_TELEMETRY".to_string(), "0".to_string())];
        add_privacy_env(&mut env);
        assert_eq!(get(&env, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"), Some("1"));
        assert_eq!(get(&env, "DISABLE_ERROR_REPORTING"), Some("1"));
        assert_eq!(get(&env, "DISABLE_TELEMETRY"), Some("0"));
        assert_eq!(env.iter().filter(|(k, _)| k == "DISABLE_TELEMETRY").count(), 1);
    }

    #[test]
    fn resolved_env_of_every_source_has_privacy_vars() {
        for src in [
            EnvSource::Proxy { base_url: "http://127.0.0.1:1".into(), auth_token: "t".into() },
            EnvSource::Fixed(vec![("PATH".into(), "/bin".into())]),
        ] {
            let env = src.resolve().unwrap();
            assert!(get(&env, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC").is_some(), "{src:?}");
            assert!(get(&env, "DISABLE_TELEMETRY").is_some());
            assert!(get(&env, "DISABLE_ERROR_REPORTING").is_some());
        }
    }
}
