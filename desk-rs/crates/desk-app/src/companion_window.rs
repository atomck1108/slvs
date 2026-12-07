//! Компаньон на рабочем столе: отдельное окно `companion` только с аватаром — прозрачное, без рамки,
//! поверх окон (вкл/выкл), без кнопки на панели задач.
//!
//! * Страница — та же панель с `?companion=desktop` (`DesktopCompanion.tsx`). Реплики, эмоции, движения
//!   и «занята» ей пересылает панель (`BroadcastChannel`, `companion/desktop.ts`); голос не двоится —
//!   реплику берёт одна страница (`claimSay`, общий `localStorage` окон одного приложения).
//! * Положение, размер, «поверх окон» и «было открыто» — `DATA_DIR/companion-window.json`; открытое
//!   при выходе окно появляется и при следующем запуске.
//! * Клики мимо модели и кнопок уходят окнам под компаньоном. Linux (X11 и Wayland) — форма ввода
//!   окна GTK по прямоугольникам, которые шлёт страница (`companion_hit`). Windows и macOS — окно
//!   целиком пропускает мышь, пока курсор вне прямоугольников (опрос курсора).
//! * Wayland: «поверх окон» и положение окна решает композитор — GTK их не передаёт (см. README).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, LogicalSize, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use crate::{AppState, Bounds};

pub const LABEL: &str = "companion";
/// Размер окна по умолчанию (логические px): девочка почти в рост.
pub const DEFAULT_SIZE: (f64, f64) = (340.0, 520.0);
pub const MIN_SIZE: (f64, f64) = (160.0, 220.0);
const MAX_SIZE: (f64, f64) = (2400.0, 2400.0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub open: bool,
    #[serde(default = "yes")]
    pub on_top: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
}

fn yes() -> bool {
    true
}

impl Default for Prefs {
    fn default() -> Self {
        Self { open: false, on_top: true, bounds: None }
    }
}

fn file(data: &Path) -> PathBuf {
    data.join("companion-window.json")
}

pub fn load(data: &Path) -> Prefs {
    std::fs::read_to_string(file(data)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(data: &Path, prefs: &Prefs) {
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(file(data), serde_json::to_string_pretty(prefs).unwrap_or_default());
}

fn update(data: &Path, f: impl FnOnce(&mut Prefs)) -> Prefs {
    let mut p = load(data);
    f(&mut p);
    save(data, &p);
    p
}

/// Адрес страницы окна: корень той же панели с `?companion=desktop`.
pub fn page_url(base: &url::Url) -> url::Url {
    let mut u = base.clone();
    u.set_path("/");
    u.set_query(Some("companion=desktop"));
    u.set_fragment(None);
    u
}

pub fn clamp_size(w: f64, h: f64) -> (f64, f64) {
    let ok = |v: f64, lo: f64, hi: f64, def: f64| if v.is_finite() { v.clamp(lo, hi) } else { def };
    (ok(w, MIN_SIZE.0, MAX_SIZE.0, DEFAULT_SIZE.0), ok(h, MIN_SIZE.1, MAX_SIZE.1, DEFAULT_SIZE.1))
}

/// Прямоугольник `[x, y, ширина, высота]` в CSS px окна.
pub type Rect = [f64; 4];

/// Точка над моделью или кнопкой. Пустой список — окно ловит мышь целиком (модель ещё грузится).
/// Linux обходится формой ввода GTK, опрос курсора — только Windows и macOS.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn hits(rects: &[Rect], x: f64, y: f64) -> bool {
    rects.is_empty() || rects.iter().any(|r| x >= r[0] && y >= r[1] && x <= r[0] + r[2] && y <= r[1] + r[3])
}

/// Прямоугольники, пригодные для формы ввода: конечные, положительного размера, не больше 32 штук.
pub fn clean_rects(rects: Vec<Rect>) -> Vec<Rect> {
    rects
        .into_iter()
        .filter(|r| r.iter().all(|v| v.is_finite()) && r[2] >= 1.0 && r[3] >= 1.0)
        .take(32)
        .collect()
}

/// Что видит страница и трей.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub open: bool,
    pub on_top: bool,
}

/// Прямоугольники модели и кнопок от страницы окна.
#[derive(Default)]
pub struct Hit {
    rects: Mutex<Vec<Rect>>,
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<Arc<AppState>>().data_dir.clone()
}

pub fn state(app: &AppHandle) -> State {
    State { open: app.get_webview_window(LABEL).is_some(), on_top: load(&data_dir(app)).on_top }
}

fn save_bounds(data: &Path, w: &WebviewWindow) {
    let scale = w.scale_factor().unwrap_or(1.0);
    let (Ok(pos), Ok(size)) = (w.outer_position(), w.inner_size()) else { return };
    let (pos, size) = (pos.to_logical::<f64>(scale), size.to_logical::<f64>(scale));
    if size.width < 1.0 || size.height < 1.0 {
        return;
    }
    update(data, |p| p.bounds = Some(Bounds { x: pos.x, y: pos.y, width: size.width, height: size.height }));
}

/// Правый нижний угол основного монитора — место окна при первом открытии.
fn default_position(app: &AppHandle, (w, h): (f64, f64)) -> Option<(f64, f64)> {
    let m = app.primary_monitor().ok().flatten()?;
    let scale = m.scale_factor();
    let p = m.position().to_logical::<f64>(scale);
    let s = m.size().to_logical::<f64>(scale);
    Some(((p.x + s.width - w - 24.0).max(p.x), (p.y + s.height - h - 64.0).max(p.y)))
}

/// Открыть (или показать) окно компаньона.
pub fn open(app: &AppHandle) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let Some(base) = app.state::<Arc<AppState>>().url.lock().unwrap().clone() else { return Ok(()) };
    let data = data_dir(app);
    let prefs = update(&data, |p| p.open = true);
    let size = prefs.bounds.map_or(DEFAULT_SIZE, |b| clamp_size(b.width, b.height));
    let origin = base.origin();
    let nav = app.clone();
    let mut b = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::External(page_url(&base)))
        .title("S.L.V.S. — компаньон")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(prefs.on_top)
        .resizable(true)
        .min_inner_size(MIN_SIZE.0, MIN_SIZE.1)
        .inner_size(size.0, size.1)
        .disable_drag_drop_handler()
        .icon(crate::icon())?
        .on_navigation(move |u| {
            if u.origin() == origin {
                true
            } else {
                crate::open_external(&nav, u);
                false
            }
        });
    let place = prefs.bounds.filter(|bd| crate::on_screen(app, bd)).map(|bd| (bd.x, bd.y)).or_else(|| default_position(app, size));
    if let Some((x, y)) = place {
        b = b.position(x, y);
    }
    let w = b.build()?;
    crate::install_keys(&w, app.clone());
    watch_cursor(app);
    Ok(())
}

/// Закрыть окно (кнопка «В панель», трей): следующий запуск его не откроет.
pub fn close(app: &AppHandle) {
    let data = data_dir(app);
    if let Some(w) = app.get_webview_window(LABEL) {
        save_bounds(&data, &w);
        let _ = w.destroy();
    }
    update(&data, |p| p.open = false);
}

pub fn toggle(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_some() {
        close(app);
    } else if let Err(e) = open(app) {
        tracing::error!("Окно компаньона не открылось: {e}");
    }
}

pub fn set_on_top(app: &AppHandle, on: bool) {
    update(&data_dir(app), |p| p.on_top = on);
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.set_always_on_top(on);
    }
}

/// При запуске: окно было открыто при выходе — открыть снова.
pub fn restore(app: &AppHandle) {
    if load(&data_dir(app)).open {
        if let Err(e) = open(app) {
            tracing::error!("Окно компаньона не открылось: {e}");
        }
    }
}

/// Выход из приложения: запомнить место, «открыто» не сбрасывать.
pub fn on_exit(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        save_bounds(&data_dir(app), &w);
    }
}

/// События окна компаньона: место и размер — в настройки; закрытие средствами ОС (Alt+F4) — как «В панель».
pub fn on_event(window: &tauri::Window, event: &WindowEvent) {
    let app = window.app_handle();
    let Some(w) = app.get_webview_window(LABEL) else { return };
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => save_bounds(&data_dir(app), &w),
        WindowEvent::CloseRequested { .. } => {
            save_bounds(&data_dir(app), &w);
            let quitting = app.state::<Arc<AppState>>().quitting.load(std::sync::atomic::Ordering::SeqCst);
            if !quitting {
                update(&data_dir(app), |p| p.open = false);
            }
            crate::refresh_tray(app);
        }
        _ => {}
    }
}

/// Форма ввода окна (Linux): мышь ловят только модель и кнопки, остальное — окнам под ним.
#[cfg(target_os = "linux")]
fn apply_hit(w: &WebviewWindow, rects: &[Rect]) {
    use gtk::prelude::*;
    let Ok(gw) = w.gtk_window() else { return };
    if rects.is_empty() {
        gw.input_shape_combine_region(None);
        return;
    }
    let list: Vec<gtk::cairo::RectangleInt> = rects
        .iter()
        .map(|r| gtk::cairo::RectangleInt::new(r[0].floor() as i32, r[1].floor() as i32, r[2].ceil() as i32 + 1, r[3].ceil() as i32 + 1))
        .collect();
    let region = gtk::cairo::Region::create_rectangles(&list);
    gw.input_shape_combine_region(Some(&region));
}

#[cfg(not(target_os = "linux"))]
fn apply_hit(_w: &WebviewWindow, _rects: &[Rect]) {}

/// Windows и macOS: формы ввода нет — окно пропускает мышь целиком, пока курсор не над моделью.
#[cfg(not(target_os = "linux"))]
fn watch_cursor(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut ignoring = false;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            let Some(w) = app.get_webview_window(LABEL) else { return };
            let (Ok(cur), Ok(pos), Ok(scale)) = (app.cursor_position(), w.inner_position(), w.scale_factor()) else { continue };
            let (x, y) = ((cur.x - pos.x as f64) / scale, (cur.y - pos.y as f64) / scale);
            let rects = app.state::<Hit>().rects.lock().unwrap().clone();
            let ignore = !hits(&rects, x, y);
            if ignore != ignoring && w.set_ignore_cursor_events(ignore).is_ok() {
                ignoring = ignore;
            }
        }
    });
}

#[cfg(target_os = "linux")]
fn watch_cursor(_app: &AppHandle) {}

// ---------- команды страницы ----------

/// Окно компаньона: `open`, `close`, `toggle`, `top` (поверх окон вкл/выкл), `state`.
#[tauri::command]
pub fn companion_window(app: AppHandle, action: String) -> Result<State, String> {
    match action.as_str() {
        "open" => open(&app).map_err(|e| e.to_string())?,
        "close" => close(&app),
        "toggle" => toggle(&app),
        "top" => set_on_top(&app, !load(&data_dir(&app)).on_top),
        "state" => {}
        other => return Err(format!("неизвестное действие: {other}")),
    }
    crate::refresh_tray(&app);
    Ok(state(&app))
}

/// Перетащить окно (долгое нажатие на модель или ручка).
#[tauri::command]
pub fn companion_drag(window: WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

/// Размер окна из уголка страницы (у окна без рамки нет краёв, за которые тянуть).
#[tauri::command]
pub fn companion_resize(window: WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    let (w, h) = clamp_size(width, height);
    window.set_size(LogicalSize::new(w, h)).map_err(|e| e.to_string())
}

/// Где модель и кнопки (CSS px окна): клики мимо уходят окнам под компаньоном.
#[tauri::command]
pub fn companion_hit(app: AppHandle, window: WebviewWindow, rects: Vec<Rect>) {
    let rects = clean_rects(rects);
    apply_hit(&window, &rects);
    *app.state::<Hit>().rects.lock().unwrap() = rects;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_default_on_top_and_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let p = load(dir.path());
        assert_eq!(p, Prefs::default());
        assert!(p.on_top && !p.open);
        // Старый файл без on_top — «поверх окон» включено.
        std::fs::write(file(dir.path()), r#"{"open":true}"#).unwrap();
        assert_eq!(load(dir.path()), Prefs { open: true, on_top: true, bounds: None });
        let saved = Prefs { open: true, on_top: false, bounds: Some(Bounds { x: 10.0, y: 20.0, width: 300.0, height: 400.0 }) };
        save(dir.path(), &saved);
        assert_eq!(load(dir.path()), saved);
        // Испорченный файл — настройки по умолчанию.
        std::fs::write(file(dir.path()), "{").unwrap();
        assert_eq!(load(dir.path()), Prefs::default());
    }

    #[test]
    fn size_is_clamped() {
        assert_eq!(clamp_size(10.0, 10.0), MIN_SIZE);
        assert_eq!(clamp_size(f64::NAN, 500.0), (DEFAULT_SIZE.0, 500.0));
        assert_eq!(clamp_size(1e6, 300.0), (2400.0, 300.0));
    }

    #[test]
    fn hits_only_inside_rects() {
        let rects = [[100.0, 50.0, 120.0, 300.0], [0.0, 0.0, 30.0, 30.0]];
        assert!(hits(&rects, 150.0, 200.0));
        assert!(hits(&rects, 10.0, 10.0));
        assert!(!hits(&rects, 60.0, 200.0));
        assert!(!hits(&rects, 250.0, 10.0));
        // Пока страница не прислала прямоугольники, окно ловит мышь целиком.
        assert!(hits(&[], 999.0, 999.0));
    }

    #[test]
    fn clean_rects_drops_bad_ones() {
        let r = clean_rects(vec![[0.0, 0.0, 10.0, 10.0], [f64::NAN, 0.0, 10.0, 10.0], [0.0, 0.0, 0.0, 10.0]]);
        assert_eq!(r, vec![[0.0, 0.0, 10.0, 10.0]]);
        assert_eq!(clean_rects(vec![[0.0, 0.0, 5.0, 5.0]; 100]).len(), 32);
    }
}
