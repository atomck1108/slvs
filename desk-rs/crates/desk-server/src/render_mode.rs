//! Режим отрисовки окна S.L.V.S. (WebKitGTK в Tauri на Linux): `ui.renderMode` в `desk.config.json`
//! или в личном `DATA_DIR/desk.config.json`.
//!
//! * `auto` (по умолчанию) — на проприетарном драйвере NVIDIA (`/proc/driver/nvidia/version` или модуль
//!   `nvidia`/`nvidia_drm` в `/proc/modules`) выключить DMA-BUF-рендер (`WEBKIT_DISABLE_DMABUF_RENDERER=1`):
//!   с ним на NVIDIA WebKitGTK рисует медленно, мерцает или показывает пустое окно; на остальных — как есть.
//!   Гибридная графика (экран на AMD/Intel — у неё `boot_vga=1` в `/sys/class/drm/card*/device`, NVIDIA вторичная) —
//!   тоже как есть: композитор не на NVIDIA, а без DMA-BUF кадры WebGL идут копиями через процессор.
//! * `dmabuf-off` — `WEBKIT_DISABLE_DMABUF_RENDERER=1` всегда; `compositing-off` —
//!   `WEBKIT_DISABLE_COMPOSITING_MODE=1`; `system` — ничего не трогать.
//! * Если человек сам задал любую из этих переменных, окно их не трогает (какой бы ни была настройка).
//!
//! Переменные ставит `desk-app` в самом начале `main`, до первой нити и до создания WebKit (процесс
//! страницы наследует окружение). Действующий режим запоминается ([`effective`]) — его показывает
//! `GET /api/ui/render-mode`; новый режим (`POST`) — после перезапуска окна.

use std::path::Path;
use std::sync::OnceLock;

use axum::body::Bytes;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::app::{ApiError, AppState};

pub const DMABUF_VAR: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
pub const COMPOSITING_VAR: &str = "WEBKIT_DISABLE_COMPOSITING_MODE";
/// Переменные, которые окно может поставить само.
pub const VARS: [&str; 2] = [DMABUF_VAR, COMPOSITING_VAR];

/// Настройка `ui.renderMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RenderMode {
    #[default]
    Auto,
    DmabufOff,
    CompositingOff,
    System,
}

impl RenderMode {
    /// `ui` из слитого конфига; неизвестное значение — `auto`.
    pub fn from_config(ui: &Value) -> RenderMode {
        ui.get("renderMode").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
}

/// Решение: какие переменные поставить и каким получился режим.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub setting: RenderMode,
    /// Что ставить в окружение (пусто — ничего).
    pub set: Vec<(&'static str, &'static str)>,
    /// Действующий режим: `dmabuf-off`, `compositing-off`, `system` или `env` (переменные задал человек).
    pub effective: &'static str,
    /// Почему так — для журнала и настроек.
    pub reason: String,
    /// Окно рисует быстро (DMA-BUF и композитинг включены): интерфейс крутит спиннеры
    /// плавно, на частоте экрана. Иначе каждый кадр — перерисовка всего окна, и анимации экономные.
    pub smooth: bool,
}

/// Переменная выключает свой режим: WebKit считает выключением любое значение, кроме «0».
fn disables(value: Option<&str>) -> bool {
    value.is_some_and(|v| v != "0")
}

/// PCI-код производителя NVIDIA.
const NVIDIA_VENDOR: u16 = 0x10de;

/// Название производителя видеокарты по PCI-коду — для причины в журнале.
fn vendor_name(vendor: u16) -> String {
    match vendor {
        0x1002 => "AMD".into(),
        0x8086 => "Intel".into(),
        NVIDIA_VENDOR => "NVIDIA".into(),
        v => format!("{v:#06x}"),
    }
}

/// Чистое решение. `nvidia` — найден проприетарный драйвер NVIDIA; `display_vendor` — PCI-код производителя
/// карты, на которой экран (`boot_vga=1`), `None` — неизвестно; `user_vars` — какие из [`VARS`] человек уже
/// задал сам (с любым значением).
pub fn decide(setting: RenderMode, nvidia: bool, display_vendor: Option<u16>, user_vars: &[&str]) -> Decision {
    let d = |set: Vec<(&'static str, &'static str)>, effective, reason: String| {
        let smooth = set.is_empty() && user_vars.is_empty();
        Decision { setting, set, effective, reason, smooth }
    };
    if !user_vars.is_empty() {
        return d(vec![], "env", format!("заданы вручную: {}; настройка не применяется", user_vars.join(", ")));
    }
    match setting {
        RenderMode::System => d(vec![], "system", "настройка system".into()),
        RenderMode::DmabufOff => d(vec![(DMABUF_VAR, "1")], "dmabuf-off", "настройка dmabuf-off".into()),
        RenderMode::CompositingOff => d(vec![(COMPOSITING_VAR, "1")], "compositing-off", "настройка compositing-off".into()),
        RenderMode::Auto => match (nvidia, display_vendor) {
            // Экран на другой карте: композитор не на NVIDIA, DMA-BUF ему нужен (без него WebGL — копии через процессор).
            (true, Some(v)) if v != NVIDIA_VENDOR => {
                d(vec![], "system", format!("auto: гибридная графика, дисплей на {}, NVIDIA вторичная", vendor_name(v)))
            }
            (true, _) => d(vec![(DMABUF_VAR, "1")], "dmabuf-off", "auto: проприетарный драйвер NVIDIA".into()),
            (false, _) => d(vec![], "system", "auto: драйвер NVIDIA не найден".into()),
        },
    }
}

/// Проприетарный драйвер NVIDIA загружен (`proc` — обычно `/proc`). `nouveau` не считается.
pub fn nvidia_proprietary(proc: &Path) -> bool {
    if proc.join("driver/nvidia/version").is_file() {
        return true;
    }
    std::fs::read_to_string(proc.join("modules"))
        .map(|t| t.lines().any(|l| matches!(l.split_whitespace().next(), Some("nvidia" | "nvidia_drm"))))
        .unwrap_or(false)
}

/// PCI-код производителя карты, на которой экран (`boot_vga=1`; `drm` — обычно `/sys/class/drm`).
/// `None` — такой карты нет или sysfs недоступен.
pub fn display_vendor(drm: &Path) -> Option<u16> {
    let mut cards: Vec<_> = std::fs::read_dir(drm)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.strip_prefix("card").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())))
        .collect();
    cards.sort();
    cards.into_iter().find_map(|card| {
        let dev = drm.join(card).join("device");
        let read = |f: &str| std::fs::read_to_string(dev.join(f)).ok();
        if read("boot_vga")?.trim() != "1" {
            return None;
        }
        u16::from_str_radix(read("vendor")?.trim().trim_start_matches("0x"), 16).ok()
    })
}

static EFFECTIVE: OnceLock<Decision> = OnceLock::new();

/// Решение, принятое при запуске этого процесса (`None` — не окно S.L.V.S., а отдельный `desk-server`).
pub fn effective() -> Option<&'static Decision> {
    EFFECTIVE.get()
}

/// Решить и поставить переменные. Звать до первой нити процесса (`set_var` при живых нитях небезопасен).
pub fn apply(setting: RenderMode) -> &'static Decision {
    let user: Vec<&str> = VARS.into_iter().filter(|v| std::env::var_os(v).is_some()).collect();
    let nvidia = cfg!(target_os = "linux") && nvidia_proprietary(Path::new("/proc"));
    let display = if nvidia { display_vendor(Path::new("/sys/class/drm")) } else { None };
    let mut decision = decide(setting, nvidia, display, &user);
    if !cfg!(target_os = "linux") {
        // WebKitGTK только на Linux; на других системах переменные ни на что не влияют.
        decision.set.clear();
    }
    for (k, v) in &decision.set {
        std::env::set_var(k, v);
    }
    // Итог по настоящему окружению: «WEBKIT_DISABLE_DMABUF_RENDERER=0», заданный вручную, не выключает.
    decision.smooth = !cfg!(target_os = "linux") || !VARS.iter().any(|v| disables(std::env::var(v).ok().as_deref()));
    EFFECTIVE.get_or_init(|| decision)
}

// ---------- API ----------

type ApiResult = Result<Response, ApiError>;

/// Личный слой конфига: `ui.renderMode` = `mode` (остальное не трогаем).
pub fn save_setting(data_dir: &Path, mode: RenderMode) -> anyhow::Result<()> {
    let file = data_dir.join("desk.config.json");
    let mut root = match std::fs::read_to_string(&file) {
        Ok(t) => serde_json::from_str::<Value>(&t).map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(e) => return Err(e.into()),
    };
    let Some(obj) = root.as_object_mut() else { anyhow::bail!("{}: не объект JSON", file.display()) };
    let ui = obj.entry("ui").or_insert_with(|| Value::Object(Map::new()));
    if !ui.is_object() {
        *ui = Value::Object(Map::new());
    }
    ui["renderMode"] = serde_json::to_value(mode)?;
    crate::util::write_json_private(&file, &root)?;
    Ok(())
}

fn view(desk: &AppState) -> Value {
    let merged = crate::config::load_merged(&desk.paths).unwrap_or_default();
    json!({
        "setting": RenderMode::from_config(&merged["ui"]),
        "running": effective(),
    })
}

/// `GET /api/ui/render-mode` — `{ setting, running: Decision | null }`.
async fn get_route(State(desk): State<AppState>) -> ApiResult {
    Ok(Json(view(&desk)).into_response())
}

#[derive(Deserialize)]
struct SetBody {
    mode: RenderMode,
}

/// `POST /api/ui/render-mode { mode }` — сохранить в личный конфиг; действует после перезапуска окна.
async fn set_route(State(desk): State<AppState>, body: Bytes) -> ApiResult {
    let b: SetBody = serde_json::from_slice(&body).map_err(|e| ApiError::new(400, format!("Некорректный режим: {e}")))?;
    save_setting(&desk.paths.data_dir, b.mode)?;
    Ok(Json(view(&desk)).into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/ui/render-mode", get(get_route).post(set_route))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [RenderMode; 4] = [RenderMode::Auto, RenderMode::DmabufOff, RenderMode::CompositingOff, RenderMode::System];

    #[test]
    fn decisions() {
        let dmabuf = vec![(DMABUF_VAR, "1")];
        let set = |m, nv| decide(m, nv, None, &[]).set;
        assert_eq!(set(RenderMode::Auto, true), dmabuf);
        assert_eq!(set(RenderMode::Auto, false), vec![]);
        assert_eq!(decide(RenderMode::Auto, false, None, &[]).effective, "system");
        assert_eq!(decide(RenderMode::Auto, true, None, &[]).effective, "dmabuf-off");
        // Экран на NVIDIA — как без данных boot_vga; гибрид (экран на AMD/Intel) DMA-BUF не выключает.
        assert_eq!(decide(RenderMode::Auto, true, Some(NVIDIA_VENDOR), &[]).set, dmabuf);
        let hybrid = decide(RenderMode::Auto, true, Some(0x1002), &[]);
        assert_eq!((hybrid.set, hybrid.effective, hybrid.smooth), (vec![], "system", true));
        assert_eq!(hybrid.reason, "auto: гибридная графика, дисплей на AMD, NVIDIA вторичная");
        assert_eq!(decide(RenderMode::DmabufOff, true, Some(0x8086), &[]).set, dmabuf);
        for nv in [false, true] {
            assert_eq!(set(RenderMode::DmabufOff, nv), dmabuf);
            assert_eq!(set(RenderMode::CompositingOff, nv), vec![(COMPOSITING_VAR, "1")]);
            assert_eq!(set(RenderMode::System, nv), vec![]);
        }
    }

    #[test]
    fn smooth_only_without_switches() {
        assert!(decide(RenderMode::Auto, false, None, &[]).smooth);
        assert!(decide(RenderMode::System, true, None, &[]).smooth);
        assert!(!decide(RenderMode::Auto, true, None, &[]).smooth);
        assert!(!decide(RenderMode::DmabufOff, false, None, &[]).smooth);
        assert!(!decide(RenderMode::CompositingOff, false, None, &[]).smooth);
        assert!(!decide(RenderMode::System, false, None, &[DMABUF_VAR]).smooth);
        assert!(disables(Some("1")) && disables(Some("")) && !disables(Some("0")) && !disables(None));
    }

    #[test]
    fn user_env_wins() {
        for m in ALL {
            for nv in [false, true] {
                for user in [&[DMABUF_VAR][..], &[COMPOSITING_VAR], &[DMABUF_VAR, COMPOSITING_VAR]] {
                    let d = decide(m, nv, None, user);
                    assert!(d.set.is_empty(), "{m:?} {nv} {user:?}");
                    assert_eq!(d.effective, "env");
                }
            }
        }
    }

    #[test]
    fn setting_from_config() {
        assert_eq!(RenderMode::from_config(&Value::Null), RenderMode::Auto);
        assert_eq!(RenderMode::from_config(&json!({"renderMode": "dmabuf-off"})), RenderMode::DmabufOff);
        assert_eq!(RenderMode::from_config(&json!({"renderMode": "compositing-off"})), RenderMode::CompositingOff);
        assert_eq!(RenderMode::from_config(&json!({"renderMode": "system"})), RenderMode::System);
        assert_eq!(RenderMode::from_config(&json!({"renderMode": "мусор"})), RenderMode::Auto);
    }

    #[test]
    fn detects_nvidia() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        assert!(!nvidia_proprietary(p));
        std::fs::write(p.join("modules"), "nouveau 2000 0 - Live 0x0\ndrm 1 2 - Live 0x0\n").unwrap();
        assert!(!nvidia_proprietary(p));
        std::fs::write(p.join("modules"), "nvidia_drm 1 2 - Live 0x0\n").unwrap();
        assert!(nvidia_proprietary(p));
        std::fs::write(p.join("modules"), "nvidia_uvm 1 0 - Live 0x0\nnvidia 1 2 nvidia_uvm, Live 0x0\n").unwrap();
        assert!(nvidia_proprietary(p));
        std::fs::remove_file(p.join("modules")).unwrap();
        std::fs::create_dir_all(p.join("driver/nvidia")).unwrap();
        std::fs::write(p.join("driver/nvidia/version"), "NVRM version: 570").unwrap();
        assert!(nvidia_proprietary(p));
    }

    #[test]
    fn detects_display_vendor() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        assert_eq!(display_vendor(p), None);
        let card = |name: &str, vendor: &str, boot_vga: &str| {
            std::fs::create_dir_all(p.join(name).join("device")).unwrap();
            std::fs::write(p.join(name).join("device/vendor"), vendor).unwrap();
            std::fs::write(p.join(name).join("device/boot_vga"), boot_vga).unwrap();
        };
        card("card0", "0x10de\n", "0\n");
        assert_eq!(display_vendor(p), None);
        card("card0-HDMI-A-1", "0x10de\n", "1\n"); // разъём, не карта
        card("card1", "0x1002\n", "1\n");
        assert_eq!(display_vendor(p), Some(0x1002));
    }

    #[test]
    fn saves_into_personal_layer() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("desk.config.json");
        std::fs::write(&file, r#"{"redmineApiKey": "k", "ui": {"other": 1}}"#).unwrap();
        save_setting(tmp.path(), RenderMode::CompositingOff).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v, json!({"redmineApiKey": "k", "ui": {"other": 1, "renderMode": "compositing-off"}}));
        let empty = tempfile::tempdir().unwrap();
        save_setting(empty.path(), RenderMode::System).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(empty.path().join("desk.config.json")).unwrap()).unwrap();
        assert_eq!(RenderMode::from_config(&v["ui"]), RenderMode::System);
    }
}
