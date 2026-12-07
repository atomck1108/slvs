//! Сочетания клавиш уровня GTK (F5, F12, Ctrl+Q) и настройки WebView.

use super::*;

/// F5 / Ctrl+R, F12 / Ctrl+Shift+I, Ctrl+Q — на уровне GTK, без IPC со страницей (и из нативного
/// поля ввода `native_composer`). true — клавиша обработана.
#[cfg(target_os = "linux")]
pub(super) fn global_key(wv: &webkit2gtk::WebView, ev: &gtk::gdk::EventKey, app: &AppHandle) -> bool {
    use gtk::gdk::keys::constants as key;
    use gtk::gdk::ModifierType;
    use webkit2gtk::{WebInspectorExt, WebViewExt};
    let k = ev.keyval().to_lower();
    let ctrl = ev.state().contains(ModifierType::CONTROL_MASK);
    let shift = ev.state().contains(ModifierType::SHIFT_MASK);
    if k == key::F5 || (ctrl && k == key::r) {
        wv.reload();
        return true;
    }
    if k == key::F12 || (ctrl && shift && k == key::i) {
        if let Some(inspector) = wv.inspector() {
            if inspector.web_view().is_some() {
                inspector.close();
            } else {
                inspector.show();
            }
        }
        return true;
    }
    if ctrl && k == key::q {
        quit(app);
        return true;
    }
    false
}

#[cfg(target_os = "linux")]
pub(super) fn install_keys(window: &WebviewWindow, app: AppHandle) {
    let _ = window.with_webview(move |pv| {
        use gtk::prelude::*;
        use webkit2gtk::{SettingsExt, WebContextExt, WebViewExt};
        let wv = pv.inner();
        if let Some(settings) = WebViewExt::settings(&wv) {
            settings.set_enable_developer_extras(true);
            // Разговор голосом: getUserMedia в WebKitGTK по умолчанию выключен (`media.rs`).
            settings.set_enable_media_stream(true);
        }
        // Одностраничная панель: кэш страниц «назад/вперёд» и большой кэш ресурсов WebKit ей не нужны.
        if let Some(ctx) = wv.context() {
            ctx.set_cache_model(webkit2gtk::CacheModel::DocumentViewer);
        }
        wv.connect_key_press_event(move |wv, ev| {
            if global_key(wv, ev, &app) {
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
    });
}

#[cfg(not(target_os = "linux"))]
pub(super) fn install_keys(_window: &WebviewWindow, _app: AppHandle) {}
