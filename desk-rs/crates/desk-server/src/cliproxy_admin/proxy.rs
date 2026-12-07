//! Прокси учёток CLIProxy: проверка формата, маска пароля и проверка связи через прокси.
//!
//! Значения как у CLIProxyAPI (`sdk/proxyutil/proxy.go`): пусто — общий `proxy-url` конфига,
//! `direct` (или `none`) — без прокси, иначе адрес `http://`, `https://`, `socks5://`, `socks5h://`.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde::Serialize;

pub const SCHEMES: [&str; 4] = ["http://", "https://", "socks5://", "socks5h://"];
pub const FORMAT_ERROR: &str = "Прокси — адрес http://, https://, socks5:// или socks5h:// с хостом, «direct» или пусто";

/// Привести введённое значение к виду для записи: пусто, `direct` или проверенный адрес.
pub fn normalize(raw: &str) -> anyhow::Result<String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    if s.eq_ignore_ascii_case("direct") || s.eq_ignore_ascii_case("none") {
        return Ok("direct".into());
    }
    let lower = s.to_ascii_lowercase();
    if !SCHEMES.iter().any(|p| lower.starts_with(p)) || s.chars().any(char::is_whitespace) {
        bail!(FORMAT_ERROR);
    }
    let url = reqwest::Url::parse(s).map_err(|_| anyhow!(FORMAT_ERROR))?;
    if url.host_str().is_none_or(str::is_empty) {
        bail!(FORMAT_ERROR);
    }
    Ok(s.to_string())
}

/// Части адреса: (схема с `://`, логин и пароль до `@`, остальное).
fn split(s: &str) -> Option<(&str, Option<&str>, &str)> {
    let i = s.find("://")? + 3;
    let (scheme, rest) = s.split_at(i);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => Some((scheme, Some(&rest[..at]), &rest[at + 1..])),
        None => Some((scheme, None, rest)),
    }
}

/// Пароль из адреса прокси (чтобы вычистить его из текстов ошибок).
pub fn password(s: &str) -> Option<String> {
    let (_, user, _) = split(s)?;
    user?.split_once(':').map(|(_, p)| p.to_string()).filter(|p| !p.is_empty())
}

/// Адрес без пароля: `socks5://user:***@host:1080`. Логин остаётся, пароль — `***`.
pub fn mask(s: &str) -> String {
    match split(s) {
        Some((scheme, Some(user), rest)) => match user.split_once(':') {
            Some((login, p)) if !p.is_empty() => format!("{scheme}{login}:***@{rest}"),
            _ => format!("{scheme}{user}@{rest}"),
        },
        _ => s.to_string(),
    }
}

/// Хост и порт для чипа — без логина и пароля. `direct` и пустое — `None`.
pub fn host(s: &str) -> Option<String> {
    let (_, _, rest) = split(s)?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    Some(rest[..end].to_string()).filter(|h| !h.is_empty())
}

/// Значение из поля ввода: если в нём маска пароля от сохранённого адреса — подставить
/// сохранённый, иначе проверить формат. Маска от другого адреса — ошибка (пароль не известен).
pub fn resolve(input: &str, stored: Option<&str>) -> anyhow::Result<String> {
    let s = input.trim();
    if s.contains("***") {
        return match stored {
            Some(old) if mask(old) == s => Ok(old.to_string()),
            _ => bail!("В адресе прокси маска пароля «***»: введите пароль заново"),
        };
    }
    normalize(s)
}

/// Убрать пароль прокси из текста.
pub fn scrub(text: &str, proxy: &str) -> String {
    let mut out = text.replace(proxy, &mask(proxy));
    if let Some(p) = password(proxy).filter(|p| p.len() >= 3) {
        out = out.replace(&p, "***");
    }
    out
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyTest {
    pub ok: bool,
    pub ms: u64,
    pub status: Option<u16>,
    /// Куда стучались.
    pub target: String,
    /// Через что шли: маскированный адрес прокси или «direct».
    pub via: String,
    pub error: Option<String>,
}

/// Запрос к `target` через прокси `proxy` (пусто или `direct` — напрямую). Любой ответ HTTP —
/// связь есть; ошибка соединения или прокси — текст без пароля.
pub async fn check(proxy: &str, target: &str, timeout: Duration) -> ProxyTest {
    let via = if proxy.is_empty() || proxy == "direct" { "direct".to_string() } else { mask(proxy) };
    let fail = |ms: u64, e: String| ProxyTest { ok: false, ms, status: None, target: target.to_string(), via: via.clone(), error: Some(scrub(&e, proxy)) };
    let mut b = reqwest::Client::builder().timeout(timeout).connect_timeout(timeout);
    b = if via == "direct" {
        b.no_proxy()
    } else {
        match reqwest::Proxy::all(proxy) {
            Ok(p) => b.proxy(p),
            Err(e) => return fail(0, format!("{:#}", anyhow::Error::from(e))),
        }
    };
    let client = match b.build() {
        Ok(c) => c,
        Err(e) => return fail(0, format!("{:#}", anyhow::Error::from(e))),
    };
    let t0 = Instant::now();
    let res = client.get(target).send().await;
    let ms = t0.elapsed().as_millis() as u64;
    match res {
        Ok(r) => ProxyTest { ok: true, ms, status: Some(r.status().as_u16()), target: target.to_string(), via, error: None },
        Err(e) => {
            let mut msg = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                msg.push_str(": ");
                msg.push_str(&s.to_string());
                src = s.source();
            }
            fail(ms, msg)
        }
    }
}

/// Адрес провайдера для проверки: base-url учётки или известный адрес по типу.
pub fn target_for(provider: &str, base_url: Option<&str>) -> String {
    if let Some(b) = base_url.map(str::trim).filter(|b| b.starts_with("http://") || b.starts_with("https://")) {
        return b.to_string();
    }
    let p = provider.to_ascii_lowercase();
    if p.contains("codex") || p.contains("openai") {
        "https://api.openai.com/".into()
    } else if p.contains("gemini") || p.contains("vertex") || p.contains("antigravity") {
        "https://generativelanguage.googleapis.com/".into()
    } else {
        "https://api.anthropic.com/".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_like_cliproxy() {
        assert_eq!(normalize("").unwrap(), "");
        assert_eq!(normalize("  DIRECT ").unwrap(), "direct");
        assert_eq!(normalize("none").unwrap(), "direct");
        for ok in ["http://h:3128", "https://u:p@h", "socks5://1.2.3.4:1080", "socks5h://user:pa%40ss@proxy.example:1080"] {
            assert_eq!(normalize(ok).unwrap(), ok);
        }
        for bad in ["ftp://h", "h:3128", "socks4://h", "http://", "http://u:p@", "http://h :1", "мусор"] {
            assert_eq!(normalize(bad).unwrap_err().to_string(), FORMAT_ERROR, "{bad}");
        }
    }

    #[test]
    fn masks_password_and_host() {
        assert_eq!(mask("socks5://user:secret@h:1080"), "socks5://user:***@h:1080");
        assert_eq!(mask("http://user@h:3128/x"), "http://user@h:3128/x");
        assert_eq!(mask("http://h:3128"), "http://h:3128");
        assert_eq!(mask("direct"), "direct");
        assert_eq!(mask("http://u:p@ss@h"), "http://u:***@h");
        assert_eq!(host("socks5://user:secret@h:1080"), Some("h:1080".into()));
        assert_eq!(host("http://h/"), Some("h".into()));
        assert_eq!(host("direct"), None);
        assert_eq!(password("socks5://user:secret@h"), Some("secret".into()));
        assert_eq!(scrub("connect socks5://user:secret@h failed (secret)", "socks5://user:secret@h"), "connect socks5://user:***@h failed (***)");
    }

    #[test]
    fn resolve_keeps_stored_password() {
        let old = "socks5://user:secret@h:1080";
        assert_eq!(resolve("socks5://user:***@h:1080", Some(old)).unwrap(), old);
        assert!(resolve("socks5://user:***@other:1080", Some(old)).is_err());
        assert!(resolve("socks5://user:***@h:1080", None).is_err());
        assert_eq!(resolve("socks5://user:new@h:1080", Some(old)).unwrap(), "socks5://user:new@h:1080");
        assert_eq!(resolve("", Some(old)).unwrap(), "");
    }

}
