//! Вложения чата Claude (`uploads.ts`): файлы сохраняются в `DATA_DIR/uploads/<проект>/`.
//! Картинки ещё и уходят модели блоком image; остальное Claude читает по пути
//! (папка проекта передаётся в `--add-dir`).

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{bail, Context};
use base64::Engine;
use regex::Regex;

use crate::types::{ChatAttachment, IncomingAttachment, InlineImage, SavedAttachment};

/// Предел одного вложения в мегабайтах — для текстов ошибок.
pub const MAX_FILE_MB: usize = 50;
/// Предел одного вложения (чат, доска, буфер обмена, файл с диска, `share_file`).
pub const MAX_FILE: usize = MAX_FILE_MB * 1024 * 1024;
pub const MAX_FILES: usize = 10;
/// Модель принимает картинку блоком до ~5 МБ; больше — только файлом.
pub const MAX_INLINE_IMAGE: usize = 5 * 1024 * 1024;
/// Картинок блоком `image` в одном сообщении: у API больше 20 картинок в запросе — жёстче предел
/// размера, а всего их в запросе (со всей историей разговора) не больше 100. Остальные — путями.
pub const MAX_INLINE_PER_MESSAGE: usize = 20;
/// Всех картинок блоком в одном сообщении, байт (до base64): остальные модель читает по пути сама,
/// когда они ей нужны, а не получает в контекст все сразу.
pub const MAX_INLINE_TOTAL: usize = 8 * 1024 * 1024;
const INLINE_IMAGE: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

/// «Файл больше 50 МБ: имя».
pub fn too_big(name: &str) -> String {
    format!("Файл больше {MAX_FILE_MB} МБ: {name}")
}

/// Формат, который модель принимает блоком `image` (до [`MAX_INLINE_IMAGE`]).
pub fn inline_mime(mime: &str) -> bool {
    INLINE_IMAGE.contains(&mime)
}

/// Бюджет картинок блоком на одно сообщение: по порядку, пока влезают в
/// [`MAX_INLINE_TOTAL`] и [`MAX_INLINE_PER_MESSAGE`]; не влезшая уходит путём, а следующая,
/// поменьше, ещё может пройти.
#[derive(Debug, Default)]
pub struct InlineBudget {
    count: usize,
    bytes: usize,
}

impl InlineBudget {
    /// Взять картинку размером `size` байт блоком; `false` — модель получит только путь.
    pub fn take(&mut self, size: usize) -> bool {
        if self.count >= MAX_INLINE_PER_MESSAGE || self.bytes.saturating_add(size) > MAX_INLINE_TOTAL {
            return false;
        }
        self.count += 1;
        self.bytes += size;
        true
    }

    /// Пометка у пузыря для картинки, не влезшей в бюджет.
    pub fn note() -> String {
        format!("сверх {MAX_INLINE_PER_MESSAGE} картинок или {MAX_INLINE_TOTAL_MB} МБ блоком на сообщение: модель прочитает файл сама по пути")
    }
}

const MAX_INLINE_TOTAL_MB: usize = MAX_INLINE_TOTAL / 1024 / 1024;

/// Имя без путей и спецсимволов: `[^\w.-]+` → `_`, не длиннее 80.
pub fn safe_segment(s: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"[^A-Za-z0-9_.-]+").unwrap());
    let out: String = re.replace_all(s, "_").chars().take(80).collect();
    if out.is_empty() {
        "file".into()
    } else {
        out
    }
}

pub fn encode_uri_component(s: &str) -> String {
    // encodeURIComponent: всё, кроме A-Z a-z 0-9 - _ . ! ~ * ' ( ).
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct Uploads {
    root: PathBuf,
}

impl Uploads {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self, project_id: &str) -> PathBuf {
        self.root.join(safe_segment(project_id))
    }

    pub fn ensure_dir(&self, project_id: &str) -> anyhow::Result<PathBuf> {
        let dir = self.dir(project_id);
        std::fs::create_dir_all(&dir).with_context(|| format!("папка {}", dir.display()))?;
        Ok(dir)
    }

    /// Файл для `GET /api/claude/uploads/:pid/:file`; `None` — имя с путями или файла нет.
    pub fn file_for_url(&self, pid: &str, file: &str) -> Option<PathBuf> {
        static NAME: OnceLock<Regex> = OnceLock::new();
        let ok = NAME.get_or_init(|| Regex::new(r"^[A-Za-z0-9_.-]+$").unwrap());
        if !ok.is_match(pid) || !ok.is_match(file) || pid == ".." || file == ".." || pid == "." || file == "." {
            return None;
        }
        let full = self.dir(pid).join(file);
        full.is_file().then_some(full)
    }

    pub fn save(&self, project_id: &str, list: &[IncomingAttachment]) -> anyhow::Result<Vec<SavedAttachment>> {
        if list.is_empty() {
            return Ok(Vec::new());
        }
        if list.len() > MAX_FILES {
            bail!("Не больше {MAX_FILES} файлов за раз");
        }
        let dir = self.ensure_dir(project_id)?;
        let engine = base64::engine::general_purpose::STANDARD;
        let mut budget = InlineBudget::default();
        list.iter()
            .map(|a| {
                let buf = engine.decode(a.data.trim()).map_err(|_| anyhow::anyhow!("Некорректное вложение"))?;
                if buf.is_empty() {
                    bail!("Пустой файл: {}", a.name);
                }
                if buf.len() > MAX_FILE {
                    bail!(too_big(&a.name));
                }
                let base = a.name.rsplit(['/', '\\']).next().unwrap_or("").replace('\0', "_");
                let base = if base.is_empty() { "file".to_string() } else { base };
                let stamp = radix36(chrono::Utc::now().timestamp_millis() as u64);
                let rand = &uuid::Uuid::new_v4().simple().to_string()[..6];
                let file_name = format!("{stamp}-{rand}-{}", safe_segment(&base));
                let full = dir.join(&file_name);
                write_private(&full, &buf)?;
                let mime = a.mime.to_lowercase();
                let image = mime.starts_with("image/");
                let inline = (inline_mime(&mime) && buf.len() <= MAX_INLINE_IMAGE && budget.take(buf.len()))
                    .then(|| InlineImage { mime: mime.clone(), data: a.data.trim().to_string() });
                Ok(SavedAttachment {
                    name: base,
                    image,
                    url: format!("/api/claude/uploads/{}/{}", encode_uri_component(&safe_segment(project_id)), encode_uri_component(&file_name)),
                    path: full,
                    inline,
                })
            })
            .collect()
    }

    /// Обратно из пути в истории сессии; `None` — файл не из папки вложений.
    pub fn attachment_from_path(&self, name: &str, full: &str) -> Option<ChatAttachment> {
        let rel = Path::new(full).strip_prefix(&self.root).ok()?;
        let parts: Vec<&str> = rel
            .components()
            .map(|c| match c {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        let [pid, file, ..] = parts.as_slice() else { return None };
        static IMG: OnceLock<Regex> = OnceLock::new();
        let img = IMG.get_or_init(|| Regex::new(r"(?i)\.(png|jpe?g|gif|webp|bmp|svg|heic|avif)$").unwrap());
        Some(ChatAttachment {
            name: name.to_string(),
            image: img.is_match(file),
            url: format!("/api/claude/uploads/{}/{}", encode_uri_component(pid), encode_uri_component(file)),
            note: None,
        })
    }
}

fn radix36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

fn write_private(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).with_context(|| format!("запись {}", path.display()))?;
    f.write_all(data)?;
    Ok(())
}

/// Строка в тексте сообщения: по ней Claude находит файл, а история восстанавливает вложение.
pub fn attach_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^\[Вложение: (.+?) — (/.+)\]$").unwrap())
}

pub fn attachment_lines(saved: &[SavedAttachment]) -> String {
    saved.iter().map(|a| format!("[Вложение: {} — {}]", a.name, a.path.display())).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let up = Uploads::new(dir.path().join("uploads"));
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG....");
        let saved = up
            .save(
                "mega struct",
                &[
                    IncomingAttachment { name: "../a b.png".into(), mime: "image/PNG".into(), data: png.clone() },
                    IncomingAttachment { name: "notes.txt".into(), mime: "text/plain".into(), data: base64::engine::general_purpose::STANDARD.encode("hi") },
                ],
            )
            .unwrap();
        assert_eq!(saved[0].name, "a b.png");
        assert!(saved[0].image);
        assert_eq!(saved[0].inline.as_ref().unwrap().mime, "image/png");
        assert!(saved[1].inline.is_none());
        assert!(saved[0].url.starts_with("/api/claude/uploads/mega_struct/"));
        assert!(saved[0].path.starts_with(dir.path().join("uploads").join("mega_struct")));
        assert_eq!(std::fs::read(&saved[1].path).unwrap(), b"hi");

        let lines = attachment_lines(&saved);
        let caps: Vec<_> = attach_line_re().captures_iter(&lines).collect();
        assert_eq!(caps.len(), 2);
        let back = up.attachment_from_path(&caps[0][1], &caps[0][2]).unwrap();
        assert_eq!(back, saved[0].chat());
        assert!(up.attachment_from_path("x", "/etc/passwd").is_none());

        let file = saved[1].path.file_name().unwrap().to_str().unwrap();
        assert!(up.file_for_url("mega_struct", file).is_some());
        assert!(up.file_for_url("..", file).is_none());

        assert!(up.save("p", &[IncomingAttachment { name: "e".into(), mime: String::new(), data: String::new() }]).is_err());
    }

    #[test]
    fn limits_and_inline_budget() {
        let dir = tempfile::tempdir().unwrap();
        let up = Uploads::new(dir.path().join("uploads"));
        let b64 = |n: usize| base64::engine::general_purpose::STANDARD.encode(vec![1u8; n]);
        let att = |name: &str, mime: &str, n: usize| IncomingAttachment { name: name.into(), mime: mime.into(), data: b64(n) };
        let err = up.save("p", &[att("big.bin", "application/octet-stream", MAX_FILE + 1024 * 1024)]).unwrap_err();
        assert_eq!(err.to_string(), "Файл больше 50 МБ: big.bin");
        let mb = 1024 * 1024;
        // 4 + 4 МБ — блоками (ровно бюджет), третья — путём.
        let saved = up.save("p", &[att("a.png", "image/png", 4 * mb), att("b.png", "image/png", 4 * mb), att("c.png", "image/png", 1024)]).unwrap();
        assert_eq!(saved.iter().map(|a| a.inline.is_some()).collect::<Vec<_>>(), [true, true, false]);

        let mut budget = InlineBudget::default();
        assert!((0..MAX_INLINE_PER_MESSAGE).all(|_| budget.take(1)));
        assert!(!budget.take(1));
        assert!(InlineBudget::note().contains("модель прочитает файл сама"));
    }
}
