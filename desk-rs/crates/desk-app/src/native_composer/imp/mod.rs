//! Нативное поле на GTK: окно-хозяин, команды страницы, общие помощники.

mod edit;
mod events;
mod field;
mod paint;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gtk::gdk;
use gtk::gdk::keys::constants as key;
use gtk::glib;
use gtk::prelude::*;
use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};
use webkit2gtk::WebViewExt;

use super::*;

use edit::{latin, note_edit, restore, snapshot};
use events::connect;
use field::{apply_style, close, open, place};
use paint::{paint_now, trace_painted};

/// Окно со страницей и полями поверх неё (только главное окно; живёт в главном потоке GTK).
struct Host {
    wv: webkit2gtk::WebView,
    overlay: gtk::Overlay,
    app: AppHandle,
    fields: HashMap<String, Field>,
    serial: u32,
}

#[derive(Clone)]
struct Field {
    scroll: gtk::ScrolledWindow,
    view: gtk::TextView,
    st: Rc<RefCell<FieldState>>,
}

#[derive(Default)]
struct FieldState {
    id: String,
    class: String,
    provider: Option<gtk::CssProvider>,
    rect: Rect,
    style: Style,
    visible: bool,
    disabled: bool,
    can_send_empty: bool,
    empty: bool,
    /// Высота поля в пикселях окна (по тексту).
    height: i32,
    preedit: bool,
    /// Изменение текста ещё не отрисовано (для SLVS_INPUT_TRACE).
    trace_pending: bool,
    /// Отрисовка сразу после изменения уже заказана (`paint_now`).
    paint_queued: bool,
    /// Перестановка поля после раскладки уже заказана (`queue_place`).
    place_queued: bool,
    undo: Vec<(String, i32)>,
    redo: Vec<(String, i32)>,
    last_edit: Option<(Instant, bool)>,
    restoring: bool,
    /// Сигнал набора странице (пауза анимаций, как у <textarea>).
    typing: TypingThrottle,
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static TRACE: RefCell<Option<std::fs::File>> = const { RefCell::new(None) };
}

/// WebView страницы (None, пока окно не установило поля).
fn webview() -> Option<webkit2gtk::WebView> {
    HOST.with(|h| h.borrow().as_ref().map(|h| h.wv.clone()))
}

/// Вернуть фокус странице: спрятанное или закрытое поле в фокусе оставило бы окно без фокуса.
fn focus_page() {
    if let Some(wv) = webview() {
        wv.grab_focus();
    }
}

fn emit(id: &str, t: &str, extra: Value) {
    if let Some(wv) = webview() {
        #[allow(deprecated)]
        wv.run_javascript(&event_js(id, t, extra), None::<&gtk::gio::Cancellable>, |_| {});
    }
}

/// Событие странице от поля `st`.
fn emit_for(st: &RefCell<FieldState>, t: &str, extra: Value) {
    let id = st.borrow().id.clone();
    emit(&id, t, extra);
}

fn zoom() -> f64 {
    webview().map(|wv| wv.zoom_level()).filter(|z| *z > 0.0).unwrap_or(1.0)
}

/// Главное окно: WebView переезжает в `gtk::Overlay` (так же переносит его и сам wry), поля — поверх.
pub fn install(window: &WebviewWindow, app: AppHandle) {
    // SLVS_NATIVE_COMPOSER=0 — запасной выход и замер «до»: остаётся `<textarea>` страницы.
    if std::env::var("SLVS_NATIVE_COMPOSER").is_ok_and(|v| v == "0") {
        return;
    }
    if let Some(path) = std::env::var_os("SLVS_INPUT_TRACE") {
        TRACE.with(|t| *t.borrow_mut() = std::fs::OpenOptions::new().create(true).append(true).open(path).ok());
    }
    let _ = window.with_webview(move |pv| {
        let wv = pv.inner();
        let Some(parent) = wv.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) else {
            tracing::warn!("нативное поле ввода: WebView не в GtkBox — остаётся поле страницы");
            return;
        };
        let overlay = gtk::Overlay::new();
        parent.remove(&wv);
        overlay.add(&wv);
        parent.pack_start(&overlay, true, true, 0);
        overlay.show();
        wv.show();
        wv.grab_focus();
        // Перезагрузка страницы: её поля уходят вместе с ней.
        wv.connect_load_changed(|_, ev| {
            if ev == webkit2gtk::LoadEvent::Started {
                let ids: Vec<String> = HOST.with(|h| h.borrow().as_ref().map(|h| h.fields.keys().cloned().collect()).unwrap_or_default());
                for id in ids {
                    close(&id);
                }
            }
        });
        HOST.with(|h| *h.borrow_mut() = Some(Host { wv, overlay, app, fields: HashMap::new(), serial: 0 }));
    });
}

/// Команда страницы `composer` (синхронная команда Tauri — в главном потоке).
pub fn command(window: WebviewWindow, op: Op) -> Result<Value, String> {
    if window.label() != "main" || !gtk::is_initialized_main_thread() {
        return Ok(Value::Bool(false));
    }
    if HOST.with(|h| h.borrow().is_none()) {
        return Ok(Value::Bool(false));
    }
    Ok(match op {
        Op::Open { id, rect, style, text } => {
            close(&id);
            open(&id, rect, style, &text);
            Value::Bool(true)
        }
        Op::Update { id, rect, style, visible, disabled, can_send_empty } => {
            with_field(&id, |f| {
                {
                    let mut st = f.st.borrow_mut();
                    if let Some(r) = rect {
                        st.rect = r;
                    }
                    if let Some(v) = visible {
                        st.visible = v;
                    }
                    if let Some(d) = disabled {
                        st.disabled = d;
                    }
                    if let Some(c) = can_send_empty {
                        st.can_send_empty = c;
                    }
                }
                if let Some(s) = style {
                    apply_style(f, s);
                }
                place(f);
            });
            Value::Bool(true)
        }
        Op::SetText { id, text } => {
            with_field(&id, |f| set_text(f, &text));
            Value::Bool(true)
        }
        Op::Restore { id, text } => {
            with_field(&id, |f| {
                if text_of(&f.view).is_empty() {
                    set_text(f, &text);
                }
            });
            Value::Bool(true)
        }
        Op::Insert { id, text } => {
            with_field(&id, |f| {
                if let Some(b) = f.view.buffer() {
                    b.insert_at_cursor(&text);
                }
            });
            Value::Bool(true)
        }
        Op::Take { id } => {
            let text = with_field(&id, |f| {
                let t = text_of(&f.view);
                set_text(f, "");
                t
            });
            Value::String(text.unwrap_or_default())
        }
        Op::Text { id } => Value::String(with_field(&id, |f| text_of(&f.view)).unwrap_or_default()),
        Op::Focus { id } => {
            with_field(&id, |f| f.view.grab_focus());
            Value::Bool(true)
        }
        Op::Select { id, start, end, text } => {
            with_field(&id, |f| {
                let Some(b) = f.view.buffer() else { return };
                if text_of(&f.view) != text {
                    return;
                }
                let (s, e) = (b.iter_at_offset(start), b.iter_at_offset(end));
                b.select_range(&e, &s);
            });
            Value::Bool(true)
        }
        Op::Close { id } => {
            let text = with_field(&id, |f| text_of(&f.view)).unwrap_or_default();
            close(&id);
            Value::String(text)
        }
    })
}

fn with_field<R>(id: &str, f: impl FnOnce(&Field) -> R) -> Option<R> {
    // Поле достаём из HOST и отпускаем заимствование: виджеты GTK зовут обработчики синхронно.
    let field = HOST.with(|h| h.borrow().as_ref().and_then(|h| h.fields.get(id)).cloned())?;
    Some(f(&field))
}

fn text_of(view: &gtk::TextView) -> String {
    view.buffer().and_then(|b| b.text(&b.start_iter(), &b.end_iter(), false)).map(|s| s.to_string()).unwrap_or_default()
}

fn set_text(f: &Field, text: &str) {
    if let Some(b) = f.view.buffer() {
        b.set_text(text);
        b.place_cursor(&b.end_iter());
    }
}
