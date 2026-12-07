//! Доступ: localhost или привязанное устройство из домашней сети и Tailscale (`guard`).

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::json;

use crate::devices::DEVICE_COOKIE;
use crate::types::*;

use super::{deny_json, ApiError, AppState};

/// Метка входа: окно на ПК (false) или удалённый вход для телефона (true).
#[derive(Clone, Copy, Debug)]
pub struct Remote(pub bool);

/// Привязанное устройство текущего запроса.
#[derive(Clone, Debug, Default)]
pub struct CurrentDevice(pub Option<DeviceInfo>);

static LOCAL_HOST: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$").unwrap());
/// Только с ПК — то, что требует физического доступа к компьютеру, а не настройки: телефон —
/// удалённый вход в ту же панель, и привязанное устройство настраивает всё остальное (Telegram,
/// CLIProxy, внешние агенты, удалённый доступ, режим окна, удаление файлов разговоров).
/// Здесь — снимок перед перезапуском (его зовёт скрипт обновления на ПК). Остальные точки «только
/// на ПК» закрыты в своих обработчиках: `/api/local-file`, `/api/local-clipboard` и открытие папки
/// журналов в файловом менеджере (`diag.rs`), MCP для агентов `/mcp/board` (`board/mcp.rs`) и
/// `/mcp/web` (`web_mcp/rpc.rs`), relay Bothub (`bothub_usage/routes.rs`).
static PC_ONLY: Lazy<Regex> = Lazy::new(|| Regex::new(r"^/api/update/prepare-restart").unwrap());
const REMOTE_OPEN: [&str; 2] = ["/api/pair", "/api/remote/whoami"];

static REMOTE_NETS: Lazy<Vec<ipnet::IpNet>> = Lazy::new(|| {
    [
        "127.0.0.0/8", // tailscale serve проксирует с loopback
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "100.64.0.0/10", // Tailscale
        "::1/128",
        "fc00::/7", // ULA, в т. ч. Tailscale IPv6
        "fe80::/10",
    ]
    .iter()
    .map(|s| s.parse().unwrap())
    .collect()
});

/// Host запроса — localhost (для путей не из `/api/`: защита от DNS rebinding).
pub fn is_local_host(host: &str) -> bool {
    LOCAL_HOST.is_match(host)
}

/// Адрес клиента без `::ffff:`.
pub fn client_ip(addr: Option<&SocketAddr>) -> Option<IpAddr> {
    let ip = addr?.ip();
    Some(match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    })
}

/// Частные сети и Tailscale.
pub fn allowed_remote_ip(ip: Option<IpAddr>) -> bool {
    ip.is_some_and(|ip| REMOTE_NETS.iter().any(|n| n.contains(&ip)))
}

pub(super) fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn origin_host(origin: &str) -> Option<String> {
    let u = url::Url::parse(origin).ok()?;
    let host = u.host_str()?;
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    Some(match u.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    })
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for v in headers.get_all(header::COOKIE) {
        let Ok(s) = v.to_str() else { continue };
        for part in s.split(';') {
            let mut kv = part.trim().splitn(2, '=');
            if kv.next() == Some(name) {
                let raw = kv.next().unwrap_or("");
                let raw = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(raw);
                return Some(percent_decode(raw));
            }
        }
    }
    None
}

pub(super) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() && s.is_char_boundary(i + 3) {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Проверка доступа (порт `app.use('*', …)`).
pub async fn guard(State(desk): State<AppState>, mut req: Request, next: Next) -> Response {
    let remote = req.extensions().get::<Remote>().map(|r| r.0).unwrap_or(false);
    let path = req.uri().path().to_string();
    let is_api = path.starts_with("/api/");
    req.extensions_mut().insert(CurrentDevice(None));
    let headers = req.headers().clone();
    if !remote {
        if !is_api {
            return next.run(req).await;
        }
        let host = header_str(&headers, "host").unwrap_or("");
        if !LOCAL_HOST.is_match(host) {
            return deny_json(403, "Только localhost");
        }
        if let Some(origin) = header_str(&headers, "origin") {
            if req.method() != Method::GET {
                match origin_host(origin) {
                    Some(h) if LOCAL_HOST.is_match(&h) => {}
                    Some(_) => return deny_json(403, "Чужой Origin"),
                    None => return deny_json(403, "Некорректный Origin"),
                }
            }
        }
        return next.run(req).await;
    }

    let ip = client_ip(req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| &c.0));
    if !allowed_remote_ip(ip) {
        return (StatusCode::FORBIDDEN, [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")], "Доступ только из домашней сети и Tailscale")
            .into_response();
    }
    // Фронт (страница, ассеты, манифест) — без токена: иначе телефон не откроет страницу привязки.
    if !is_api {
        return next.run(req).await;
    }
    let host = header_str(&headers, "x-forwarded-host").or(header_str(&headers, "host")).unwrap_or("");
    if let Some(origin) = header_str(&headers, "origin") {
        if req.method() != Method::GET {
            match origin_host(origin) {
                Some(h) if h == host => {}
                Some(_) => return deny_json(403, "Чужой Origin"),
                None => return deny_json(403, "Некорректный Origin"),
            }
        }
    }
    let ip_s = ip.map(|i| i.to_string());
    let device = desk.devices.by_token(cookie_value(&headers, DEVICE_COOKIE).as_deref(), ip_s.as_deref());
    if device.is_none() && !REMOTE_OPEN.contains(&path.as_str()) {
        return ApiError::with(401, json!({ "error": "Устройство не привязано", "pair": true })).into_response();
    }
    if PC_ONLY.is_match(&path) {
        return deny_json(403, "Только на этом компьютере");
    }
    req.extensions_mut().insert(CurrentDevice(device));
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn remote_ip_allowlist() {
        let ip = |s: &str| Some(s.parse::<IpAddr>().unwrap());
        for ok in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.1.5", "100.64.0.1", "100.127.255.254", "::1", "fd7a:115c:a1e0::1", "fe80::1"] {
            assert!(allowed_remote_ip(ip(ok)), "{ok}");
        }
        for bad in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "2001:db8::1", "192.169.0.1"] {
            assert!(!allowed_remote_ip(ip(bad)), "{bad}");
        }
        assert!(!allowed_remote_ip(None));
        let mapped: SocketAddr = "[::ffff:192.168.1.5]:1".parse().unwrap();
        assert_eq!(client_ip(Some(&mapped)), ip("192.168.1.5"));
    }

    #[test]
    fn hosts_and_cookies() {
        assert!(LOCAL_HOST.is_match("localhost:4317") && LOCAL_HOST.is_match("127.0.0.1") && LOCAL_HOST.is_match("[::1]:1"));
        assert!(!LOCAL_HOST.is_match("evil.com") && !LOCAL_HOST.is_match("localhost.evil.com"));
        assert_eq!(origin_host("http://localhost:4317").as_deref(), Some("localhost:4317"));
        assert_eq!(origin_host("http://[::1]:5").as_deref(), Some("[::1]:5"));
        assert_eq!(origin_host("garbage"), None);
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; desk_device=tok%2Den; b=2"));
        assert_eq!(cookie_value(&h, DEVICE_COOKIE).as_deref(), Some("tok-en"));
    }

    /// Настройки — и с привязанного телефона; только с ПК — снимок перед перезапуском.
    #[test]
    fn pc_only_is_not_settings() {
        assert!(PC_ONLY.is_match("/api/update/prepare-restart"));
        for open in [
            "/api/update",
            "/api/update/apply",
            "/api/update/check",
            "/api/remote/status",
            "/api/remote/pair-code",
            "/api/remote/devices/x",
            "/api/remote/tailscale",
            "/api/ui/render-mode",
            "/api/cliproxy/admin/keys",
            "/api/external-agents",
            "/api/external-agents/tokens",
            "/api/telegram/token",
            "/api/claude/sessions/stored/x",
        ] {
            assert!(!PC_ONLY.is_match(open), "{open}");
        }
    }
}
