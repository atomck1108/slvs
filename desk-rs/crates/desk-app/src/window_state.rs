//! Положение главного окна (`DATA_DIR/window.json`).

use super::*;

// ---------- положение окна ----------

#[derive(Default, Debug, PartialEq, Serialize, Deserialize, Clone, Copy)]
pub(super) struct Bounds {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct WindowState {
    #[serde(default)]
    pub(super) bounds: Option<Bounds>,
    #[serde(default)]
    pub(super) maximized: Option<bool>,
}

pub(super) fn load_window_state(data: &Path) -> WindowState {
    std::fs::read_to_string(data.join("window.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub(super) fn save_window_state(data: &Path, window: &WebviewWindow) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) else { return };
    let pos = pos.to_logical::<f64>(scale);
    let size = size.to_logical::<f64>(scale);
    let maximized = window.is_maximized().unwrap_or(false);
    // У развёрнутого окна размеры — экрана; храним прошлые обычные.
    let mut state = load_window_state(data);
    if !maximized {
        state.bounds = Some(Bounds { x: pos.x, y: pos.y, width: size.width, height: size.height });
    }
    state.maximized = Some(maximized);
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(data.join("window.json"), serde_json::to_string(&state).unwrap_or_default());
}

/// Окно с прошлого запуска могло остаться на отключённом мониторе.
pub(super) fn on_screen(app: &AppHandle, b: &Bounds) -> bool {
    app.available_monitors().unwrap_or_default().iter().any(|m| {
        let scale = m.scale_factor();
        let p = m.position().to_logical::<f64>(scale);
        let s = m.size().to_logical::<f64>(scale);
        let ox = (p.x + s.width).min(b.x + b.width) - p.x.max(b.x);
        let oy = (p.y + s.height).min(b.y + b.height) - p.y.max(b.y);
        ox > 100.0 && oy > 100.0
    })
}
