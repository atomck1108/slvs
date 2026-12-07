//! Наряды и фоны компаньона.
//!
//! Наряды — только модели, загруженные владельцем: своя модель `custom.vrm` (наряд `custom`) и
//! `outfits/<имя>.vrm`. Встроенной модели нет (в репозитории и сборках файлов моделей нет): пока
//! владелец ничего не загрузил, нарядов нет и компаньон выключен (`super::has_model`).
//! Фоны полноэкранного режима: встроенные градиенты ([`BUILTIN_BACKGROUNDS`]) и свои картинки
//! `backgrounds/<имя>.<png|jpg|webp>`. Имена — как у движений: латиница, цифры, `-`, `_`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Встроенные фоны (то же — `BUILTIN_BACKGROUNDS` в `web/src/companion/outfits.ts`).
pub const BUILTIN_BACKGROUNDS: [&str; 5] = ["default", "sunset", "night", "sakura", "sky"];
/// Своя модель из 386dfce6 (`custom.vrm`) — наряд с этим именем.
pub const CUSTOM: &str = "custom";
pub const MAX_OUTFITS: usize = 20;
pub const MAX_BACKGROUNDS: usize = 30;
pub const MAX_BACKGROUND: usize = 8 * 1024 * 1024;
const IMAGE_EXT: [&str; 3] = ["png", "jpg", "webp"];

pub fn outfits_dir(data_dir: &Path) -> PathBuf {
    super::dir(data_dir).join("outfits")
}

pub fn backgrounds_dir(data_dir: &Path) -> PathBuf {
    super::dir(data_dir).join("backgrounds")
}

/// Имя наряда или фона из имени файла (`Летнее платье.vrm` → `vrm`-расширение снимается).
pub fn item_name(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let stem = match raw.rsplit_once('.') {
        Some((s, ext)) if ["vrm", "png", "jpg", "jpeg", "webp"].contains(&ext.to_ascii_lowercase().as_str()) => s,
        _ => raw,
    };
    let mut out = String::new();
    for c in stem.chars() {
        let c = c.to_ascii_lowercase();
        out.push(if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' });
    }
    let out = out.trim_matches('_').to_string();
    (!out.is_empty() && out.len() <= 40 && out.chars().any(|c| c.is_ascii_alphanumeric())).then_some(out)
}

/// Загруженные наряды `(имя, размер)` по алфавиту.
pub fn uploaded_outfits(data_dir: &Path) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = std::fs::read_dir(outfits_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.strip_suffix(".vrm")?.to_string();
            (item_name(&name).as_deref() == Some(name.as_str())).then(|| (name, e.metadata().map(|m| m.len()).unwrap_or(0)))
        })
        .collect();
    v.sort();
    v
}

/// Все имена нарядов: `custom` (если есть своя модель), потом загруженные. Пусто — модели нет.
pub fn outfit_names(data_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if super::model_file(data_dir).is_file() {
        v.push(CUSTOM.into());
    }
    v.extend(uploaded_outfits(data_dir).into_iter().map(|(n, _)| n));
    v
}

/// Наряды для веба: `{ name, kind: custom|uploaded, size, label? }`.
pub fn outfits_view(data_dir: &Path, custom_label: Option<&str>) -> Value {
    let mut v: Vec<Value> = Vec::new();
    if let Ok(m) = std::fs::metadata(super::model_file(data_dir)) {
        v.push(json!({ "name": CUSTOM, "kind": "custom", "size": m.len(), "label": custom_label.unwrap_or("custom.vrm") }));
    }
    v.extend(uploaded_outfits(data_dir).into_iter().map(|(n, size)| json!({ "name": n, "kind": "uploaded", "size": size })));
    Value::Array(v)
}

pub fn outfit_path(data_dir: &Path, name: &str) -> PathBuf {
    outfits_dir(data_dir).join(format!("{name}.vrm"))
}

/// Расширение картинки по сигнатуре: PNG, JPEG, WebP; иное — `None`.
pub fn image_ext(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Загруженные фоны `(имя, файл)` по алфавиту.
pub fn uploaded_backgrounds(data_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(backgrounds_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_str()?.to_string();
            let (name, ext) = file.rsplit_once('.')?;
            (IMAGE_EXT.contains(&ext) && item_name(name).as_deref() == Some(name)).then(|| (name.to_string(), e.path()))
        })
        .collect();
    v.sort();
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

pub fn background_names(data_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = BUILTIN_BACKGROUNDS.iter().map(|s| s.to_string()).collect();
    v.extend(uploaded_backgrounds(data_dir).into_iter().map(|(n, _)| n));
    v
}

pub fn backgrounds_view(data_dir: &Path) -> Value {
    let mut v: Vec<Value> = BUILTIN_BACKGROUNDS.iter().map(|n| json!({ "name": n, "kind": "builtin" })).collect();
    v.extend(uploaded_backgrounds(data_dir).into_iter().map(|(n, p)| json!({ "name": n, "kind": "uploaded", "size": std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) })));
    Value::Array(v)
}

pub fn background_file(data_dir: &Path, name: &str) -> Option<PathBuf> {
    uploaded_backgrounds(data_dir).into_iter().find(|(n, _)| n == name).map(|(_, p)| p)
}

/// Убрать прежние файлы фона с этим именем (другое расширение).
pub fn remove_background(data_dir: &Path, name: &str) {
    for ext in IMAGE_EXT {
        let _ = std::fs::remove_file(backgrounds_dir(data_dir).join(format!("{name}.{ext}")));
    }
}

/// Действующий наряд: выбранный, если он есть, иначе первая доступная модель (`custom`, потом
/// загруженные по алфавиту); моделей нет — `None`.
pub fn current_outfit(data_dir: &Path, chosen: Option<&str>) -> Option<String> {
    let names = outfit_names(data_dir);
    chosen.and_then(|c| names.iter().find(|n| *n == c)).or_else(|| names.first()).cloned()
}

pub fn current_background(data_dir: &Path, chosen: Option<&str>) -> String {
    chosen.filter(|c| background_names(data_dir).iter().any(|n| n == c)).unwrap_or("default").to_string()
}
