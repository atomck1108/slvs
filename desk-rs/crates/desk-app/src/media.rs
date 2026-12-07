//! Микрофон в окне (разговор голосом с компаньоном). Окно открывает только свою панель на
//! `127.0.0.1`, поэтому запрос микрофона от неё разрешаем без лишнего диалога: включает разговор
//! владелец в настройках, а слушает панель только при нажатой кнопке или в режиме «без рук».
//! Чужим страницам (их окно не открывает, но на всякий случай), камере, экрану и остальному
//! отвечает сам движок (`Default`: WebKitGTK отказывает, WebView2 и WKWebView спрашивают).
//!
//! - Linux (WebKitGTK): захват звука выключен в настройках движка — его включает `install_keys`
//!   (`enable_media_stream`); звук берёт GStreamer системы (pulsesrc/pipewiresrc).
//! - Windows (WebView2): разрешение через событие `PermissionRequested`; первое обращение Windows
//!   может отклонить, если в «Параметры → Конфиденциальность → Микрофон» запрещено классическим
//!   приложениям.
//! - macOS (WKWebView): нужен `NSMicrophoneUsageDescription` (`Info.plist` рядом с
//!   `tauri.conf.json`); при первом обращении система спросит доступ к микрофону сама.

use tauri::webview::{PermissionKind, PermissionResponse};

/// Страница — своя панель: http(s) на петле.
pub fn own_panel(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            None => false,
        }
}

/// Ответ на запрос разрешения от страницы `url`.
pub fn decide(kind: PermissionKind, url: Option<&url::Url>) -> PermissionResponse {
    match kind {
        PermissionKind::Microphone if url.is_some_and(own_panel) => PermissionResponse::Allow,
        _ => PermissionResponse::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> url::Url {
        url::Url::parse(s).unwrap()
    }

    #[test]
    fn microphone_only_for_own_panel() {
        let allow = |s: &str| matches!(decide(PermissionKind::Microphone, Some(&u(s))), PermissionResponse::Allow);
        assert!(allow("http://127.0.0.1:4317/"));
        assert!(allow("http://localhost:4317/p/slvs"));
        assert!(allow("http://[::1]:4317/"));
        assert!(!allow("https://example.com/"));
        assert!(!allow("http://100.64.0.5:4317/"), "панель по сети — решает движок, не окно");
        assert!(!allow("file:///tmp/x.html"));
        assert!(matches!(decide(PermissionKind::Microphone, None), PermissionResponse::Default));
        assert!(matches!(decide(PermissionKind::Camera, Some(&u("http://127.0.0.1:4317/"))), PermissionResponse::Default), "камера не нужна");
    }
}
