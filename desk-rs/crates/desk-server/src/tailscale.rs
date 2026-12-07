//! Статус Tailscale и `tailscale serve` — порт `tailscale.ts`.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::bail;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;

use crate::git::{run_cmd, CmdError};
use crate::types::TailscaleStatus;

async fn ts(args: &[&str], secs: u64) -> anyhow::Result<String> {
    run_cmd("tailscale", args, None, &[], Duration::from_secs(secs)).await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct RawSelf {
    #[serde(default, rename = "DNSName")]
    dns_name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct RawStatus {
    #[serde(default)]
    backend_state: Option<String>,
    #[serde(default, rename = "Self")]
    self_: Option<RawSelf>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Handler {
    #[serde(default)]
    proxy: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Web {
    #[serde(default)]
    handlers: Option<HashMap<String, Handler>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct RawServe {
    #[serde(default)]
    web: Option<HashMap<String, Web>>,
}

/// https-адрес, который `tailscale serve` проксирует на удалённый вход панели.
fn serve_url_of(serve_json: &str, remote_port: u16) -> Option<String> {
    let serve: RawServe = serde_json::from_str(if serve_json.trim().is_empty() { "{}" } else { serve_json }).ok()?;
    let re = Regex::new(&format!(r"(127\.0\.0\.1|localhost):{remote_port}\b")).ok()?;
    let mut found = None;
    for (host_port, web) in serve.web.unwrap_or_default() {
        if web.handlers.unwrap_or_default().values().any(|h| re.is_match(h.proxy.as_deref().unwrap_or(""))) {
            found = Some(format!("https://{}", host_port.strip_suffix(":443").unwrap_or(&host_port)));
        }
    }
    found
}

pub async fn tailscale_status(remote_port: u16) -> TailscaleStatus {
    let raw: RawStatus = match ts(&["status", "--json"], 15).await {
        Ok(out) => serde_json::from_str(&out).unwrap_or_default(),
        Err(e) => {
            let text = format!("{e:#}");
            if text.contains("ENOENT") {
                return TailscaleStatus { installed: false, running: false, dns_name: None, serve_url: None, message: "Tailscale не установлен".into() };
            }
            return TailscaleStatus { installed: true, running: false, dns_name: None, serve_url: None, message: "tailscaled не запущен".into() };
        }
    };
    let running = raw.backend_state.as_deref() == Some("Running");
    let dns_name = raw
        .self_
        .and_then(|s| s.dns_name)
        .map(|d| d.strip_suffix('.').map(String::from).unwrap_or(d))
        .filter(|d| !d.is_empty());
    if !running {
        let message = if raw.backend_state.as_deref() == Some("NeedsLogin") {
            "Нужно войти: sudo tailscale up".to_string()
        } else {
            format!("Tailscale: {}", raw.backend_state.as_deref().unwrap_or("остановлен"))
        };
        return TailscaleStatus { installed: true, running: false, dns_name, serve_url: None, message };
    }
    let serve_url = match ts(&["serve", "status", "--json"], 15).await {
        Ok(out) => serve_url_of(&out, remote_port),
        Err(_) => None,
    };
    let message = match &serve_url {
        Some(u) => format!("Панель в tailnet: {u}"),
        None => "Tailscale работает, панель в tailnet не опубликована".into(),
    };
    TailscaleStatus { installed: true, running: true, dns_name, serve_url, message }
}

/// Публикует удалённый вход в tailnet (HTTPS с сертификатом Tailscale) или снимает публикацию.
pub async fn set_tailscale_serve(enable: bool, remote_port: u16) -> anyhow::Result<()> {
    let target = format!("http://127.0.0.1:{remote_port}");
    let result = if enable {
        ts(&["serve", "--bg", "--https=443", &target], 20).await
    } else {
        ts(&["serve", "--https=443", "off"], 20).await
    };
    let Err(error) = result else { return Ok(()) };
    let out = match error.downcast_ref::<CmdError>() {
        Some(c) => format!("{}\n{}", c.stdout, c.stderr),
        None => String::new(),
    };
    static ENABLE_URL: Lazy<Regex> = Lazy::new(|| Regex::new(r"https://login\.tailscale\.com/f/serve\S*").unwrap());
    if let Some(m) = ENABLE_URL.find(&out) {
        bail!(
            "В tailnet не включена функция Serve. Один раз откройте {}, разрешите и нажмите кнопку снова",
            m.as_str()
        );
    }
    let text = if out.trim().is_empty() { format!("{error:#}") } else { out.trim().to_string() };
    let lower = text.to_lowercase();
    if lower.contains("access denied") || lower.contains("operator") {
        bail!("Нет прав на tailscale serve: один раз выполните sudo tailscale set --operator=$USER");
    }
    let lines: Vec<&str> = text.split('\n').collect();
    bail!("{}", lines[lines.len().saturating_sub(3)..].join(" ").trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_serve_url() {
        let json = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"pc.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:4318"}}}}}"#;
        assert_eq!(serve_url_of(json, 4318).as_deref(), Some("https://pc.tail1.ts.net"));
        assert_eq!(serve_url_of(json, 4317), None);
        assert_eq!(serve_url_of("", 4318), None);
    }
}
