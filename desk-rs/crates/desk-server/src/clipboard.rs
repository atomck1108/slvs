//! Системный буфер обмена без внешних программ: общий разбор для «родного» чтения в процессе
//! окна (desk-app, крейт `arboard`: Wayland data-control, иначе X11/XWayland; Windows) и для
//! маршрута `/api/local-clipboard`.
//!
//! Источник буфера — [`ClipboardSource`] (в тестах — подделка): список файлов → файлы с диска,
//! картинка (RGBA) → PNG, иначе текст (скопированные `file://`-ссылки и пути — тоже файлы).
//! desk-app регистрирует своё чтение через [`set_native_reader`]; сервер внутри окна читает им,
//! отдельный сервер — `wl-paste`/`xclip` как последний вариант (`diag.rs`).

use std::path::PathBuf;
use std::sync::OnceLock;

use base64::Engine;
use serde::Serialize;

use crate::diag::{parse_uri_list, read_local_file, LocalFile, MAX_LOCAL_FILE};

/// Почему формат не прочитался.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipError {
    /// В буфере нет данных этого формата (или буфер пуст) — пробуем следующий.
    Empty,
    /// Буфер не прочитать вовсе (нет дисплея, протокол не поддержан, ошибка обмена).
    Unavailable(String),
}

/// Картинка из буфера: RGBA по 4 байта на точку, строки подряд.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Что умеет системный буфер. Каждый метод читает один формат.
pub trait ClipboardSource {
    /// Список файлов (`text/uri-list`, `x-special/gnome-copied-files`, CF_HDROP).
    fn file_list(&mut self) -> Result<Vec<PathBuf>, ClipError>;
    fn image(&mut self) -> Result<RgbaImage, ClipError>;
    fn text(&mut self) -> Result<String, ClipError>;
}

/// Содержимое буфера для панели: файлы (картинка — PNG-файлом) и/или текст.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct ClipboardContent {
    pub files: Vec<LocalFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl ClipboardContent {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.text.as_deref().is_none_or(str::is_empty)
    }
}

/// RGBA → PNG.
pub fn rgba_to_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let (w, h) = (u32::try_from(img.width).map_err(|_| "картинка слишком широкая")?, u32::try_from(img.height).map_err(|_| "картинка слишком высокая")?);
    if w == 0 || h == 0 || img.rgba.len() != img.width * img.height * 4 {
        return Err(format!("картинка {w}×{h}: неверный размер данных ({} байт)", img.rgba.len()));
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::write_buffer_with_format(&mut out, &img.rgba, w, h, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|e| format!("PNG: {e}"))?;
    Ok(out.into_inner())
}

fn png_file(png: Vec<u8>) -> Result<LocalFile, String> {
    if png.len() as u64 > MAX_LOCAL_FILE {
        return Err("Картинка в буфере больше 25 МБ".into());
    }
    Ok(LocalFile {
        name: format!("буфер-{}.png", chrono::Local::now().format("%H%M%S")),
        mime: "image/png".into(),
        size: png.len() as u64,
        data: base64::engine::general_purpose::STANDARD.encode(&png),
    })
}

/// Файлы с диска по путям (не больше `MAX_MESSAGE_FILES`, папки пропускаются).
pub fn files_from(paths: Vec<PathBuf>) -> Result<Vec<LocalFile>, String> {
    let mut out = Vec::new();
    for p in paths.into_iter().take(crate::uploads::MAX_MESSAGE_FILES) {
        if p.is_dir() {
            continue;
        }
        out.push(read_local_file(&p)?);
    }
    Ok(out)
}

/// Читает буфер: файлы, затем картинку, затем текст. Ошибка — только если буфер не прочитать
/// ни одним способом; пустой буфер — пустой ответ.
pub fn read_from(src: &mut dyn ClipboardSource) -> Result<ClipboardContent, String> {
    let mut errors: Vec<String> = Vec::new();
    let mut note = |e: ClipError| {
        if let ClipError::Unavailable(m) = e {
            if !errors.contains(&m) {
                errors.push(m);
            }
        }
    };
    match src.file_list() {
        Ok(paths) => {
            // Только локальные файлы: ссылки не на диск arboard уже отбросил.
            let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_absolute()).collect();
            if !paths.is_empty() {
                let files = files_from(paths)?;
                if !files.is_empty() {
                    return Ok(ClipboardContent { files, text: None });
                }
            }
        }
        Err(e) => note(e),
    }
    match src.image() {
        Ok(img) => return Ok(ClipboardContent { files: vec![png_file(rgba_to_png(&img)?)?], text: None }),
        Err(e) => note(e),
    }
    match src.text() {
        Ok(text) => {
            // Скопированные ссылки file:// (или пути) — файлы; иначе обычный текст.
            let trimmed = text.trim();
            if trimmed.starts_with("file://") {
                let paths = parse_uri_list(trimmed);
                if !paths.is_empty() {
                    return Ok(ClipboardContent { files: files_from(paths)?, text: None });
                }
            }
            return Ok(ClipboardContent { files: vec![], text: Some(text).filter(|t| !t.is_empty()) });
        }
        Err(e) => note(e),
    }
    if errors.is_empty() {
        return Ok(ClipboardContent::default());
    }
    Err(errors.join("; "))
}

/// Чтение буфера окном S.L.V.S. (в его процессе, без внешних программ).
pub type NativeReader = dyn Fn() -> Result<ClipboardContent, String> + Send + Sync;

static NATIVE: OnceLock<Box<NativeReader>> = OnceLock::new();

/// desk-app регистрирует своё чтение буфера; сервер внутри окна читает им в `/api/local-clipboard`.
pub fn set_native_reader(f: Box<NativeReader>) {
    let _ = NATIVE.set(f);
}

pub fn native_reader() -> Option<&'static NativeReader> {
    NATIVE.get().map(|b| b.as_ref())
}

/// Сообщение для владельца, когда буфер не прочитался ничем.
pub fn unavailable_message(reasons: &[String]) -> String {
    format!("Буфер обмена недоступен: {}", reasons.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        files: Option<Result<Vec<PathBuf>, ClipError>>,
        image: Option<Result<RgbaImage, ClipError>>,
        text: Option<Result<String, ClipError>>,
    }

    impl ClipboardSource for Fake {
        fn file_list(&mut self) -> Result<Vec<PathBuf>, ClipError> {
            self.files.clone().unwrap_or(Err(ClipError::Empty))
        }
        fn image(&mut self) -> Result<RgbaImage, ClipError> {
            self.image.clone().unwrap_or(Err(ClipError::Empty))
        }
        fn text(&mut self) -> Result<String, ClipError> {
            self.text.clone().unwrap_or(Err(ClipError::Empty))
        }
    }

    fn red_2x1() -> RgbaImage {
        RgbaImage { width: 2, height: 1, rgba: vec![255, 0, 0, 255, 0, 0, 255, 128] }
    }

    #[test]
    fn rgba_becomes_png() {
        let png = rgba_to_png(&red_2x1()).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let back = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (2, 1));
        assert_eq!(back.into_raw(), red_2x1().rgba);
        assert!(rgba_to_png(&RgbaImage { width: 2, height: 2, rgba: vec![0; 4] }).unwrap_err().contains("размер"));
        assert!(rgba_to_png(&RgbaImage { width: 0, height: 0, rgba: vec![] }).is_err());
    }

    #[test]
    fn image_from_fake_clipboard() {
        let mut src = Fake { image: Some(Ok(red_2x1())), text: Some(Ok("не текст".into())), ..Default::default() };
        let c = read_from(&mut src).unwrap();
        assert_eq!(c.files.len(), 1);
        assert_eq!(c.files[0].mime, "image/png");
        assert!(c.files[0].name.ends_with(".png"));
        assert!(c.text.is_none());
    }

    #[test]
    fn files_win_over_image_and_are_read_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("Скрин 1.png");
        std::fs::write(&a, b"\x89PNG").unwrap();
        let mut src = Fake {
            files: Some(Ok(vec![a.clone(), dir.path().to_path_buf(), PathBuf::from("rel.txt")])),
            image: Some(Ok(red_2x1())),
            ..Default::default()
        };
        let c = read_from(&mut src).unwrap();
        assert_eq!(c.files.len(), 1);
        assert_eq!((c.files[0].name.as_str(), c.files[0].mime.as_str(), c.files[0].size), ("Скрин 1.png", "image/png", 4));
        // Нет файла на диске — ошибка с путём, а не тишина.
        let mut src = Fake { files: Some(Ok(vec![dir.path().join("нет.png")])), ..Default::default() };
        assert!(read_from(&mut src).unwrap_err().contains("нет.png"));
    }

    #[test]
    fn text_and_file_uris_in_text() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a b.txt");
        std::fs::write(&a, b"hi").unwrap();
        let uri = format!("file://{}\r\n", a.display().to_string().replace(' ', "%20"));
        let mut src = Fake { text: Some(Ok(uri)), ..Default::default() };
        let c = read_from(&mut src).unwrap();
        assert_eq!(c.files.len(), 1);
        assert_eq!(c.files[0].name, "a b.txt");
        let mut src = Fake { text: Some(Ok("/etc/hosts — это текст".into())), ..Default::default() };
        let c = read_from(&mut src).unwrap();
        assert_eq!((c.files.len(), c.text.as_deref()), (0, Some("/etc/hosts — это текст")));
    }

    #[test]
    fn empty_and_unavailable() {
        assert!(read_from(&mut Fake::default()).unwrap().is_empty());
        let down = ClipError::Unavailable("нет дисплея".into());
        let mut src = Fake { files: Some(Err(down.clone())), image: Some(Err(down.clone())), text: Some(Err(down.clone())) };
        assert_eq!(read_from(&mut src).unwrap_err(), "нет дисплея");
        // Один формат недоступен, другой прочитался — не ошибка.
        let mut src = Fake { files: Some(Err(down)), image: Some(Ok(red_2x1())), ..Default::default() };
        assert_eq!(read_from(&mut src).unwrap().files.len(), 1);
        assert_eq!(unavailable_message(&["a".into(), "b".into()]), "Буфер обмена недоступен: a; b");
    }

}
