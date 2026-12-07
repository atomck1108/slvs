//! Куда идут запросы Claude: локальный CLIProxy — порт `cliproxy.ts`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::bail;

use crate::config::Env;

const DEFAULT_URL: &str = "http://127.0.0.1:8317";

pub fn keys_file(env: &dyn Env) -> PathBuf {
    env.var("CLIPROXY_KEYS")
        .map(PathBuf::from)
        .unwrap_or_else(|| env.home().join(".cli-proxy-api").join("keys.env"))
}

/// `KEY=value` построчно; `#` — комментарий, кавычки вокруг значения снимаются, CRLF и BOM файла
/// из Блокнота Windows не мешают (тот же разбор, что у сессий Claude).
pub fn parse_env_file(text: &str) -> HashMap<String, String> {
    desk_claude::cliproxy::parse_env_text(text)
}

/// Разобранные `keys.env` (по пути); перечитываются, когда файл поменялся.
static KEYS: crate::util::FileCache<Arc<HashMap<String, String>>> = crate::util::FileCache::new();

fn read_keys(env: &dyn Env) -> (PathBuf, Arc<HashMap<String, String>>) {
    let file = keys_file(env);
    let keys = KEYS.get(&file, |p| Arc::new(std::fs::read_to_string(p).map(|t| parse_env_file(&t)).unwrap_or_default()));
    (file, keys)
}

fn pick(env: &dyn Env, keys: &HashMap<String, String>, name: &str) -> Option<String> {
    env.var(name).filter(|s| !s.is_empty()).or_else(|| keys.get(name).cloned().filter(|s| !s.is_empty()))
}

/// Адрес и ключ CLIProxy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliproxyTarget {
    pub base_url: String,
    pub token: String,
    pub keys_file: PathBuf,
}

pub fn cliproxy_target(env: &dyn Env) -> anyhow::Result<CliproxyTarget> {
    let (file, keys) = read_keys(env);
    let Some(token) = pick(env, &keys, "CLIPROXY_CLIENT_KEY") else {
        bail!("Нет ключа CLIProxy (CLIPROXY_CLIENT_KEY) в {}", file.display())
    };
    let base_url = pick(env, &keys, "CLIPROXY_BASE_URL").unwrap_or_else(|| DEFAULT_URL.into()).trim_end_matches('/').to_string();
    Ok(CliproxyTarget { base_url, token, keys_file: file })
}

/// Значение из окружения или из `keys.env` CLIProxy (пустое — нет).
pub fn env_or_keys(env: &dyn Env, name: &str) -> Option<String> {
    let (_, keys) = read_keys(env);
    pick(env, &keys, name)
}

/// Ключ управляющего API CLIProxy (лимиты учёток).
pub fn management_key(env: &dyn Env) -> Option<String> {
    let (_, keys) = read_keys(env);
    pick(env, &keys, "CLIPROXY_MANAGEMENT_KEY")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::fake_env;

    #[test]
    fn env_file_and_target() {
        let parsed = parse_env_file("# c\nA=1\nB = \"two\"\n=x\nC='3'\n");
        assert_eq!(parsed["A"], "1");
        assert_eq!(parsed["B"], "two");
        assert_eq!(parsed["C"], "3");
        let tmp = tempfile::tempdir().unwrap();
        let mut env = fake_env(tmp.path());
        assert!(cliproxy_target(&env).is_err());
        std::fs::create_dir_all(tmp.path().join(".cli-proxy-api")).unwrap();
        std::fs::write(tmp.path().join(".cli-proxy-api/keys.env"), "CLIPROXY_CLIENT_KEY=k\nCLIPROXY_BASE_URL=http://x:1/\n").unwrap();
        let t = cliproxy_target(&env).unwrap();
        assert_eq!((t.base_url.as_str(), t.token.as_str()), ("http://x:1", "k"));
        env.vars.insert("CLIPROXY_CLIENT_KEY".into(), "env".into());
        assert_eq!(cliproxy_target(&env).unwrap().token, "env");
        assert_eq!(management_key(&env), None);
    }
}
