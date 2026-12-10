//! Буфер обмена в процессе окна (крейт `arboard`), без `wl-paste`/`xclip`: Wayland — протокол
//! data-control (KWin его поддерживает), нет его — X11 через XWayland (это arboard делает сам),
//! Windows — свой API. Разбор (файлы → картинка → текст) — `desk_server::clipboard`.
//!
//! Страница панели зовёт команду `read_clipboard` (`window.__TAURI_INTERNALS__.invoke`), а сервер
//! внутри окна читает тем же кодом в `/api/local-clipboard` ([`register`]).

use std::path::PathBuf;

use desk_server::clipboard::{self, ClipError, ClipboardContent, ClipboardSource, RgbaImage};

struct Arboard(arboard::Clipboard);

fn clip_err(e: arboard::Error) -> ClipError {
    match e {
        arboard::Error::ContentNotAvailable => ClipError::Empty,
        other => ClipError::Unavailable(other.to_string()),
    }
}

impl ClipboardSource for Arboard {
    fn file_list(&mut self) -> Result<Vec<PathBuf>, ClipError> {
        self.0.get().file_list().map_err(clip_err)
    }
    fn image(&mut self) -> Result<RgbaImage, ClipError> {
        let img = self.0.get_image().map_err(clip_err)?;
        Ok(RgbaImage { width: img.width, height: img.height, rgba: img.bytes.into_owned() })
    }
    fn text(&mut self) -> Result<String, ClipError> {
        self.0.get_text().map_err(clip_err)
    }
}

/// Чем сеанс мог бы дать буфер — для текста ошибки.
fn session_hint(wayland: bool, x11: bool) -> &'static str {
    let lang = crate::lang();
    match (wayland, x11) {
        (false, false) => lang.tr(
            "нет WAYLAND_DISPLAY и DISPLAY — окно запущено вне графического сеанса",
            "no WAYLAND_DISPLAY or DISPLAY: the window runs outside a graphical session",
        ),
        (true, false) => lang.tr(
            "Wayland без протокола data-control, а DISPLAY (XWayland) не задан",
            "Wayland without the data-control protocol, and DISPLAY (XWayland) is not set",
        ),
        (_, true) => lang.tr("X11/XWayland не отдал буфер", "X11/XWayland did not return the clipboard"),
    }
}

/// Открыть буфер и прочитать его; `Err` — причина без префикса.
pub fn read_with<S: ClipboardSource>(open: impl FnOnce() -> Result<S, String>) -> Result<ClipboardContent, String> {
    let mut src = open()?;
    clipboard::read_from(&mut src)
}

fn open_arboard() -> Result<Arboard, String> {
    arboard::Clipboard::new().map(Arboard).map_err(|e| {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();
        format!("{e} ({})", session_hint(wayland, x11))
    })
}

/// Родное чтение буфера (блокирует: звать из `spawn_blocking`).
pub fn read_native() -> Result<ClipboardContent, String> {
    read_with(open_arboard)
}

/// Сервер внутри окна читает буфер этим же кодом.
pub fn register() {
    clipboard::set_native_reader(Box::new(read_native));
}

/// Команда для страницы: `{ files: [{name, mime, size, data}], text? }`.
#[tauri::command]
pub async fn read_clipboard() -> Result<ClipboardContent, String> {
    let r = tauri::async_runtime::spawn_blocking(read_native).await.map_err(|e| e.to_string()).and_then(|r| r);
    r.map_err(|e| {
        tracing::warn!("буфер обмена (окно): {e}");
        clipboard::unavailable_message(&[e])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Option<RgbaImage>, Result<String, ClipError>);

    impl ClipboardSource for Fake {
        fn file_list(&mut self) -> Result<Vec<PathBuf>, ClipError> {
            Err(ClipError::Empty)
        }
        fn image(&mut self) -> Result<RgbaImage, ClipError> {
            self.0.clone().ok_or(ClipError::Empty)
        }
        fn text(&mut self) -> Result<String, ClipError> {
            self.1.clone()
        }
    }

    #[test]
    fn wiring_with_fake_clipboard() {
        let img = RgbaImage { width: 1, height: 1, rgba: vec![1, 2, 3, 255] };
        let c = read_with(|| Ok(Fake(Some(img), Err(ClipError::Empty)))).unwrap();
        assert_eq!(c.files[0].mime, "image/png");
        let c = read_with(|| Ok(Fake(None, Ok("привет".into())))).unwrap();
        assert_eq!(c.text.as_deref(), Some("привет"));
        assert!(read_with(|| Ok(Fake(None, Err(ClipError::Empty)))).unwrap().is_empty());
        assert_eq!(read_with::<Fake>(|| Err("нет дисплея".into())).unwrap_err(), "нет дисплея");
        let down = Fake(None, Err(ClipError::Unavailable("X11: отказ".into())));
        assert_eq!(read_with(|| Ok(down)).unwrap_err(), "X11: отказ");
    }

    #[test]
    fn capability_allows_panel_origin() {
        let cap: serde_json::Value = serde_json::from_str(include_str!("../capabilities/clipboard.json")).unwrap();
        assert_eq!(cap["permissions"], serde_json::json!(["allow-read-clipboard"]));
        let pats: Vec<tauri::utils::acl::RemoteUrlPattern> =
            cap["remote"]["urls"].as_array().unwrap().iter().map(|u| u.as_str().unwrap().parse().unwrap()).collect();
        let ok = |u: &str| pats.iter().any(|p| p.test(&u.parse().unwrap()));
        assert!(ok("http://localhost:4317/"));
        assert!(ok("http://127.0.0.1:5173/board?x=1"));
        assert!(!ok("https://example.com/"));
        assert!(!ok("http://evil.localhost.example:4317/"));
    }

    /// Настоящий буфер (X11/Wayland): `CLIP_EXPECT=image|files|text cargo test -p desk-app live_clipboard -- --ignored`.
    #[test]
    #[ignore]
    fn live_clipboard() {
        let c = read_native().unwrap();
        let kinds: Vec<&str> = c.files.iter().map(|f| f.mime.as_str()).collect();
        eprintln!("файлы: {kinds:?}, текст: {:?}", c.text);
        match std::env::var("CLIP_EXPECT").as_deref() {
            Ok("image") => assert_eq!(kinds, ["image/png"]),
            Ok("files") => assert!(!c.files.is_empty()),
            Ok("text") => assert!(c.text.is_some()),
            _ => {}
        }
    }
}
