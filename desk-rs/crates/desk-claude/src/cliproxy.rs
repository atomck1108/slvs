//! Учётка Claude для сессий панели — локальный CLIProxy (`cliproxy.ts`): он сам выбирает подписку.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::bail;

pub const DEFAULT_URL: &str = "http://127.0.0.1:8317";

pub fn keys_file() -> PathBuf {
    if let Ok(p) = std::env::var("CLIPROXY_KEYS") {
        return PathBuf::from(p);
    }
    dirs::home_dir().unwrap_or_default().join(".cli-proxy-api").join("keys.env")
}

/// `KEY=value` построчно, `#` — комментарий, кавычки вокруг значения снимаются.
pub fn parse_env_file(path: &Path) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return HashMap::new() };
    parse_env_text(&text)
}

/// BOM в начале (файл сохранён Блокнотом Windows) снимается: иначе первый ключ не находится.
pub fn parse_env_text(text: &str) -> HashMap<String, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(eq) = trimmed.find('=') else { continue };
        if eq == 0 {
            continue;
        }
        let key = trimmed[..eq].trim();
        let mut value = trimmed[eq + 1..].trim();
        value = value.strip_prefix(['\'', '"']).unwrap_or(value);
        value = value.strip_suffix(['\'', '"']).unwrap_or(value);
        if !key.is_empty() {
            out.insert(key.to_string(), value.to_string());
        }
    }
    out
}

/// Окружение процесса, затем входная оболочка (из меню KDE переменных `.zshrc` в процессе нет).
fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| crate::shell_env::login().get(false).get(key).cloned().filter(|v| !v.is_empty()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliproxyTarget {
    pub base_url: String,
    pub token: String,
    pub keys_file: PathBuf,
}

/// Куда панель шлёт запросы Claude.
pub fn cliproxy_target() -> anyhow::Result<CliproxyTarget> {
    let file = keys_file();
    let keys = parse_env_file(&file);
    let Some(token) = env_nonempty("CLIPROXY_CLIENT_KEY").or_else(|| keys.get("CLIPROXY_CLIENT_KEY").cloned().filter(|v| !v.is_empty()))
    else {
        bail!("Нет ключа CLIProxy (CLIPROXY_CLIENT_KEY) в {}", file.display());
    };
    let base = env_nonempty("CLIPROXY_BASE_URL")
        .or_else(|| keys.get("CLIPROXY_BASE_URL").cloned().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| DEFAULT_URL.to_string());
    Ok(CliproxyTarget { base_url: base.trim_end_matches('/').to_string(), token, keys_file: file })
}

/// Окружение процесса Claude Code: наследует текущий процесс, но учётку берёт у CLIProxy.
/// Чужой `ANTHROPIC_API_KEY` из оболочки сюда не попадает — иначе запрос уйдёт мимо прокси.
pub fn claude_process_env() -> anyhow::Result<Vec<(String, String)>> {
    let target = cliproxy_target()?;
    Ok(proxy_env(std::env::vars(), &target))
}

pub fn proxy_env(vars: impl IntoIterator<Item = (String, String)>, target: &CliproxyTarget) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = vars
        .into_iter()
        .filter(|(k, _)| !matches!(k.as_str(), "ANTHROPIC_API_KEY" | "ANTHROPIC_AUTH_TOKEN" | "ANTHROPIC_BASE_URL"))
        .collect();
    env.push(("ANTHROPIC_BASE_URL".into(), target.base_url.clone()));
    env.push(("ANTHROPIC_AUTH_TOKEN".into(), target.token.clone()));
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_file() {
        let keys = parse_env_text("# c\nCLIPROXY_CLIENT_KEY='abc'\n CLIPROXY_BASE_URL = \"http://x:1/\" \n=bad\nnoeq\n");
        assert_eq!(keys["CLIPROXY_CLIENT_KEY"], "abc");
        assert_eq!(keys["CLIPROXY_BASE_URL"], "http://x:1/");
        assert_eq!(keys.len(), 2);
    }

    #[test]
    fn drops_foreign_keys() {
        let target = CliproxyTarget { base_url: "http://p".into(), token: "t".into(), keys_file: PathBuf::new() };
        let env = proxy_env(
            [("ANTHROPIC_API_KEY".to_string(), "x".to_string()), ("PATH".to_string(), "/bin".to_string())],
            &target,
        );
        assert_eq!(
            env,
            vec![
                ("PATH".into(), "/bin".into()),
                ("ANTHROPIC_BASE_URL".into(), "http://p".into()),
                ("ANTHROPIC_AUTH_TOKEN".into(), "t".into())
            ]
        );
    }
}
