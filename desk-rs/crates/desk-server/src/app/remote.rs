//! Удалённый доступ: привязка телефона, устройства, Tailscale, push.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

use crate::desk::Desk;
use crate::devices::DEVICE_COOKIE;
use crate::tailscale::{set_tailscale_serve, tailscale_status};
use crate::types::*;

use super::access::{allowed_remote_ip, client_ip, header_str, CurrentDevice, Remote};
use super::{body_json, ok_json, ok_true, ApiError, ApiResult, AppState};

/// Адреса ПК в домашней сети (без docker-мостов и VPN-туннелей).
pub fn lan_urls(port: u16) -> Vec<String> {
    static SKIP: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(docker|br-|veth|virbr|tun|tailscale|lo)").unwrap());
    let mut out = Vec::new();
    for iface in if_addrs::get_if_addrs().unwrap_or_default() {
        if SKIP.is_match(&iface.name) || iface.is_loopback() {
            continue;
        }
        if let IpAddr::V4(v4) = iface.ip() {
            if allowed_remote_ip(Some(IpAddr::V4(v4))) {
                let url = format!("http://{v4}:{port}");
                if !out.contains(&url) {
                    out.push(url);
                }
            }
        }
    }
    out
}

async fn remote_status_of(desk: &Desk) -> RemoteStatus {
    let port = desk.config().remote.port;
    RemoteStatus {
        enabled: desk.config().remote.enabled && desk.remote_listening.load(Ordering::SeqCst),
        port,
        lan_urls: lan_urls(port),
        tailscale: tailscale_status(port).await,
        devices: desk.devices.list(),
        pairing: desk.devices.pair_code_active(),
        push: PushInfo { subscriptions: desk.push.subscription_count() },
    }
}

async fn whoami(State(desk): State<AppState>, Extension(remote): Extension<Remote>, Extension(dev): Extension<CurrentDevice>) -> ApiResult {
    ok_json(ClientInfo { remote: remote.0, device: dev.0, push_key: Some(desk.push.public_key().to_string()) })
}

async fn remote_status(State(desk): State<AppState>) -> ApiResult {
    ok_json(remote_status_of(&desk).await)
}

fn qr_svg(text: &str) -> anyhow::Result<String> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M)?;
    Ok(code.render::<qrcode::render::svg::Color>().quiet_zone(true).build())
}

/// Новый код привязки и QR-коды со ссылками: через Tailscale (если опубликовано) и по домашней сети.
async fn pair_code(State(desk): State<AppState>) -> ApiResult {
    let status = remote_status_of(&desk).await;
    if !status.enabled {
        return Err(ApiError::new(409, format!("Удалённый вход не запущен (порт {} занят или выключен)", desk.config().remote.port)));
    }
    let (code, expires_at) = desk.devices.create_pair_code();
    let mut bases: Vec<(String, String)> = Vec::new();
    if let Some(u) = &status.tailscale.serve_url {
        bases.push(("Tailscale (везде)".into(), u.clone()));
    }
    for u in &status.lan_urls {
        bases.push(("Домашний Wi-Fi".into(), u.clone()));
    }
    let mut links = Vec::new();
    for (label, base) in bases {
        let url = format!("{base}/#pair={code}");
        links.push(json!({ "label": label, "svg": qr_svg(&url)?, "url": url }));
    }
    ok_json(json!({ "code": code, "expiresAt": expires_at, "links": links }))
}

async fn device_delete(State(desk): State<AppState>, Path(id): Path<String>) -> ApiResult {
    if !desk.devices.revoke(&id) {
        return Err(ApiError::new(404, "Устройство не найдено"));
    }
    desk.push.drop_device(&id);
    ok_true()
}

async fn remote_tailscale(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let v: Value = body_json(&body)?;
    let enable = v.get("enable").map(|e| e.as_bool().unwrap_or(!e.is_null())).unwrap_or(false);
    set_tailscale_serve(enable, desk.config().remote.port).await?;
    ok_json(remote_status_of(&desk).await)
}

/// Телефон меняет одноразовый код на токен устройства (в HttpOnly-cookie).
async fn pair(
    State(desk): State<AppState>,
    Extension(remote): Extension<Remote>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    if !remote.0 {
        return Err(ApiError::new(400, "Привязка нужна только для удалённого входа"));
    }
    let v: Value = body_json(&body)?;
    let as_text = |k: &str| v.get(k).map(|x| x.as_str().map(String::from).unwrap_or_else(|| if x.is_null() { String::new() } else { x.to_string() })).unwrap_or_default();
    let ip = client_ip(Some(&addr)).map(|i| i.to_string());
    match desk.devices.redeem(&as_text("code"), &as_text("label"), ip.as_deref()) {
        Ok((device, token)) => {
            let https = header_str(&headers, "x-forwarded-proto") == Some("https");
            let cookie = format!(
                "{DEVICE_COOKIE}={token}; Max-Age={}; Path=/; HttpOnly;{} SameSite=Strict",
                365 * 24 * 60 * 60,
                if https { " Secure;" } else { "" }
            );
            desk.bus.emit(DeskEvent::SessionsChanged);
            let mut res = Json(json!({ "device": device })).into_response();
            res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
            Ok(res)
        }
        Err(e) => Err(ApiError::new(400, format!("{e:#}"))),
    }
}

async fn push_subscribe(State(desk): State<AppState>, Extension(dev): Extension<CurrentDevice>, body: Bytes) -> ApiResult {
    let v: Value = body_json(&body)?;
    let device = dev.0.map(|d| d.id).unwrap_or_else(|| "local".into());
    desk.push.subscribe(&device, v.get("subscription").cloned().unwrap_or(Value::Null))?;
    ok_true()
}

async fn push_unsubscribe(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let v: Value = body_json(&body)?;
    desk.push.unsubscribe(v.get("endpoint").and_then(Value::as_str).unwrap_or(""));
    ok_true()
}

async fn push_test(State(desk): State<AppState>, Extension(dev): Extension<CurrentDevice>) -> ApiResult {
    let message = PushMessage {
        title: "S.L.V.S.".into(),
        body: "Уведомления работают".into(),
        url: "#/tasks".into(),
        tag: format!("test:{}", crate::util::now_millis()),
    };
    let device = dev.0.map(|d| d.id);
    ok_json(desk.push.notify(&message, device.as_deref(), true).await)
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/remote/whoami", get(whoami))
        .route("/api/remote/status", get(remote_status))
        .route("/api/remote/pair-code", post(pair_code))
        .route("/api/remote/devices/{id}", delete(device_delete))
        .route("/api/remote/tailscale", post(remote_tailscale))
        .route("/api/pair", post(pair))
        .route("/api/push/subscribe", post(push_subscribe))
        .route("/api/push/unsubscribe", post(push_unsubscribe))
        .route("/api/push/test", post(push_test))
}
