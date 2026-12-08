//! Вложения чата Claude: файлы сохраняются в `DATA_DIR/uploads/<проект>/` — порт `uploads.ts`.

use std::path::{Path, PathBuf};

use anyhow::bail;
use base64::Engine;
use once_cell::sync::Lazy;
use rand::RngCore;
use regex::Regex;
use serde::Deserialize;

use crate::claude_api::InlineImage;
use crate::types::ChatAttachment;
use crate::util::encode_uri_component;

pub use desk_claude::uploads::{inline_mime, too_big, InlineBudget, MAX_FILE, MAX_FILES, MAX_INLINE_IMAGE, MAX_INLINE_PER_MESSAGE, MAX_INLINE_TOTAL};

/// Байт вложений (до base64) в одном запросе: файл предельного размера и ещё половина сверху.
/// Больше — панель шлёт пачками (`uploadBatches` в `attach.ts`, пачка меньше `MAX_BODY`).
pub const MAX_BATCH: usize = MAX_FILE + MAX_FILE / 2;
/// Предел тела запроса: пачка вложений в base64 плюс текст (~101 МБ). Без него axum режет тело
/// на 2 МБ; считать его от `MAX_FILES * MAX_FILE` нельзя — при 50 МБ это ~670 МБ за раз.
pub const MAX_BODY: usize = MAX_BATCH / 3 * 4 + 1024 * 1024;

/// Вложение из запроса (`data` — base64 без префикса `data:`).
#[derive(Debug, Clone, Deserialize)]
pub struct IncomingAttachment {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub data: Option<String>,
    /// Пометка панели: «уменьшена с 7,4 до 1,2 МБ» — показывается у пузыря.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedAttachment {
    pub attachment: ChatAttachment,
    pub path: String,
    pub inline: Option<InlineImage>,
}

pub fn safe_segment(s: &str) -> String {
    static BAD: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^A-Za-z0-9_.-]+").unwrap());
    let out: String = BAD.replace_all(s, "_").chars().take(80).collect();
    if out.is_empty() { "file".into() } else { out }
}

pub fn uploads_root(data_dir: &Path) -> PathBuf {
    data_dir.join("uploads")
}

pub fn uploads_dir(data_dir: &Path, project_id: &str) -> PathBuf {
    uploads_root(data_dir).join(safe_segment(project_id))
}

pub fn ensure_uploads_dir(data_dir: &Path, project_id: &str) -> std::io::Result<PathBuf> {
    let dir = uploads_dir(data_dir, project_id);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        f.write_all(data)
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)
    }
}

/// Проверяет вложение и раскодирует его: (имя без путей, содержимое).
fn decode(a: &IncomingAttachment) -> anyhow::Result<(String, Vec<u8>)> {
    let (Some(name), Some(data)) = (&a.name, &a.data) else { bail!("Некорректное вложение") };
    let buf = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(data.trim()))
        .unwrap_or_default();
    if buf.is_empty() {
        bail!("Пустой файл: {name}");
    }
    if buf.len() > MAX_FILE {
        bail!(too_big(name));
    }
    let base = name.trim_end_matches('/').rsplit('/').next().unwrap_or("").replace(['\\', '\0'], "_");
    Ok((if base.is_empty() { "file".to_string() } else { base }, buf))
}

pub fn save_attachments(data_dir: &Path, project_id: &str, list: &[IncomingAttachment]) -> anyhow::Result<Vec<SavedAttachment>> {
    if list.is_empty() {
        return Ok(vec![]);
    }
    if list.len() > MAX_FILES {
        bail!("Не больше {MAX_FILES} файлов за раз");
    }
    let dir = ensure_uploads_dir(data_dir, project_id)?;
    let mut out = Vec::new();
    for a in list {
        let (base, buf) = decode(a)?;
        let data = a.data.as_deref().unwrap_or_default();
        let mut rnd = [0u8; 3];
        rand::thread_rng().fill_bytes(&mut rnd);
        let file_name = format!("{}-{}-{}", radix36(crate::util::now_millis() as u64), hex::encode(rnd), safe_segment(&base));
        let full = dir.join(&file_name);
        write_private(&full, &buf)?;
        let mime = a.mime.clone().unwrap_or_default().to_lowercase();
        let image = mime.starts_with("image/");
        let inline = inline_mime(&mime) && buf.len() <= MAX_INLINE_IMAGE;
        let mut notes: Vec<String> = a.note.iter().filter(|n| !n.trim().is_empty()).cloned().collect();
        if image && !inline {
            notes.push(path_only_note(&mime, buf.len()));
        }
        out.push(SavedAttachment {
            attachment: ChatAttachment {
                name: base,
                image,
                url: format!(
                    "/api/claude/uploads/{}/{}",
                    encode_uri_component(&safe_segment(project_id)),
                    encode_uri_component(&file_name)
                ),
                note: (!notes.is_empty()).then(|| notes.join("; ")),
            },
            path: full.to_string_lossy().into_owned(),
            inline: inline.then(|| InlineImage { mime: mime.clone(), data: data.to_string() }),
        });
    }
    Ok(out)
}

/// Пометка у пузыря: картинку блоком модель не получит вовсе (формат или больше 5 МБ).
fn path_only_note(mime: &str, size: usize) -> String {
    if inline_mime(mime) {
        format!("{} — больше 5 МБ: модель прочитает файл сама по пути", human_size(size))
    } else {
        format!("формат {mime} модель не видит как картинку: модель прочитает файл сама по пути")
    }
}

/// Файлы с диска для сообщения модели: картинки до 5 МБ (png, jpg, gif, webp) в пределах бюджета
/// сообщения ([`InlineBudget`]) — блоками `image`, и вложения для пузыря в ленте (файлы из
/// `uploads/` — со ссылкой). Остальное — только путями в тексте, модель читает его сама.
pub fn files_for_message(data_dir: &Path, paths: &[String]) -> (Vec<InlineImage>, Vec<ChatAttachment>) {
    let mut images = Vec::new();
    let mut shown = Vec::new();
    let mut budget = InlineBudget::default();
    for p in paths {
        let path = Path::new(p);
        let mime = crate::shared_files::mime_of(path);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let size = std::fs::metadata(path).map(|m| m.len() as usize).unwrap_or(usize::MAX);
        let fits = inline_mime(&mime) && size <= MAX_INLINE_IMAGE;
        let inline = fits && budget.take(size);
        if inline {
            if let Ok(buf) = std::fs::read(path) {
                images.push(InlineImage { mime: mime.clone(), data: base64::engine::general_purpose::STANDARD.encode(buf) });
            }
        }
        if let Some(url) = std::fs::canonicalize(path).ok().and_then(|c| crate::shared_files::upload_url(data_dir, &c)) {
            let image = mime.starts_with("image/") && mime != "image/svg+xml";
            let note = (image && !inline).then(|| if fits { InlineBudget::note() } else { path_only_note(&mime, size) });
            shown.push(ChatAttachment { name, image, url, note });
        }
    }
    (images, shown)
}

/// Файлов в одном сообщении чата: остальные (сверх `MAX_FILES` за запрос) панель догружает
/// пачками заранее (`POST /api/claude/uploads/:pid`) и называет в сообщении ссылками.
pub const MAX_MESSAGE_FILES: usize = 100;

/// Заранее загруженные вложения этого проекта по их ссылкам `/api/claude/uploads/<pid>/<файл>`.
pub fn load_uploaded(data_dir: &Path, project_id: &str, urls: &[String]) -> anyhow::Result<Vec<SavedAttachment>> {
    static NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9_.-]*$").unwrap());
    let prefix = format!("/api/claude/uploads/{}/", encode_uri_component(&safe_segment(project_id)));
    let dir = uploads_dir(data_dir, project_id);
    urls.iter()
        .map(|url| {
            let file = url.strip_prefix(&prefix).filter(|f| NAME.is_match(f)).ok_or_else(|| anyhow::anyhow!("Вложение не из этого проекта: {url}"))?;
            let full = dir.join(file);
            let meta = std::fs::metadata(&full).ok().filter(|m| m.is_file()).ok_or_else(|| anyhow::anyhow!("Вложения уже нет: {file}"))?;
            let mime = crate::shared_files::mime_of(&full);
            let image = mime.starts_with("image/") && mime != "image/svg+xml";
            let size = meta.len() as usize;
            let fits = inline_mime(&mime) && size <= MAX_INLINE_IMAGE;
            let inline = if fits { std::fs::read(&full).ok().map(|b| InlineImage { mime: mime.clone(), data: base64::engine::general_purpose::STANDARD.encode(b) }) } else { None };
            // Имя на диске — «<время>-<случайное>-<имя>».
            let name = file.splitn(3, '-').nth(2).unwrap_or(file).to_string();
            let note = (image && inline.is_none()).then(|| path_only_note(&mime, size));
            Ok(SavedAttachment { attachment: ChatAttachment { name, image, url: url.clone(), note }, path: full.to_string_lossy().into_owned(), inline })
        })
        .collect()
}

/// Картинки блоками — только в пределах бюджета сообщения ([`InlineBudget`], как у
/// [`files_for_message`]): лишние уходят модели путём, она прочитает их сама (Read).
pub fn cap_inline(saved: &mut [SavedAttachment]) {
    let mut budget = InlineBudget::default();
    for a in saved.iter_mut() {
        // Размер до base64: 4 символа — 3 байта.
        let Some(size) = a.inline.as_ref().map(|i| i.data.trim_end_matches('=').len() * 3 / 4) else { continue };
        if budget.take(size) {
            continue;
        }
        a.inline = None;
        let note = InlineBudget::note();
        a.attachment.note = Some(match a.attachment.note.take() {
            Some(n) => format!("{n}; {note}"),
            None => note,
        });
    }
}

/// «7,4 МБ», «512 КБ».
pub fn human_size(n: usize) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} МБ", n as f64 / 1024.0 / 1024.0).replace('.', ",")
    } else {
        format!("{} КБ", n.div_ceil(1024))
    }
}

/// Вложения задачи или цели доски: `uploads/<проект>/board/<метка>/<имя>`.
/// Папка проекта уже в `--add-dir` у сессий (и у координатора), агенты agtx читают по абсолютному пути.
/// Возвращает полные пути в порядке списка.
pub fn save_board_attachments(data_dir: &Path, project_id: &str, list: &[IncomingAttachment]) -> anyhow::Result<Vec<String>> {
    if list.is_empty() {
        return Ok(vec![]);
    }
    if list.len() > MAX_FILES {
        bail!("Не больше {MAX_FILES} файлов за раз");
    }
    // Сначала всё проверяем, чтобы при ошибке не оставлять половину файлов.
    let decoded = list.iter().map(decode).collect::<anyhow::Result<Vec<_>>>()?;
    let mut rnd = [0u8; 3];
    rand::thread_rng().fill_bytes(&mut rnd);
    let dir = uploads_dir(data_dir, project_id)
        .join("board")
        .join(format!("{}-{}", radix36(crate::util::now_millis() as u64), hex::encode(rnd)));
    std::fs::create_dir_all(&dir)?;
    let mut out = Vec::new();
    for (i, (base, buf)) in decoded.iter().enumerate() {
        let mut name = board_file_name(base);
        // Одинаковые имена в одной партии не должны затирать друг друга.
        if dir.join(&name).exists() {
            name = format!("{}-{name}", i + 1);
        }
        let full = dir.join(&name);
        write_private(&full, buf)?;
        out.push(full.to_string_lossy().into_owned());
    }
    Ok(out)
}

/// Имя файла доски: буквы любого алфавита (агент видит имя в пути), цифры, `_.-`; остальное — `_`.
fn board_file_name(base: &str) -> String {
    let mut out = String::new();
    for c in base.chars() {
        let c = if c.is_alphanumeric() || "_.-".contains(c) { c } else { '_' };
        if !(c == '_' && out.ends_with('_')) {
            out.push(c);
        }
    }
    let out: String = out.chars().take(80).collect();
    if out.is_empty() || out.chars().all(|c| c == '.') { "file".into() } else { out }
}

/// Текст задачи или цели с блоком «Вложения:» — путь на строку.
pub fn with_attachments_block(text: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return text.to_string();
    }
    let block = format!("Вложения:\n{}", paths.join("\n"));
    let text = text.trim_end();
    if text.is_empty() { block } else { format!("{text}\n\n{block}") }
}

fn radix36(mut n: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".into();
    }
    let mut s = Vec::new();
    while n > 0 {
        s.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

/// Строки в тексте сообщения: по ним Claude находит файл, а история восстанавливает вложение.
pub fn attachment_lines(saved: &[SavedAttachment]) -> String {
    saved.iter().map(|a| format!("[Вложение: {} — {}]", a.attachment.name, a.path)).collect::<Vec<_>>().join("\n")
}

/// Регулярка строки вложения (`ATTACH_LINE_RE`): группа 1 — имя, 2 — путь.
pub static ATTACH_LINE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?m)^\[Вложение: (.+?) — (/.+)\]$").unwrap());

/// Обратно из пути в истории сессии.
pub fn attachment_from_path(data_dir: &Path, name: &str, full: &str) -> Option<ChatAttachment> {
    let root = uploads_root(data_dir);
    let rel = Path::new(full).strip_prefix(&root).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.len() < 2 || parts.iter().any(|p| p == ".." || p.is_empty()) {
        return None;
    }
    let file = parts.last()?;
    static IMG: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\.(png|jpe?g|gif|webp|bmp|heic|avif)$").unwrap());
    Some(ChatAttachment {
        name: name.to_string(),
        image: IMG.is_match(file),
        url: format!("/api/claude/uploads/{}", parts.iter().map(|p| encode_uri_component(p)).collect::<Vec<_>>().join("/")),
        note: None,
    })
}

/// MIME отдаваемого вложения.
pub fn upload_mime(ext: &str) -> &'static str {
    match ext {
        ".png" => "image/png",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".bmp" => "image/bmp",
        ".avif" => "image/avif",
        ".svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploaded_batches_join_one_message_with_capped_images() {
        let tmp = tempfile::tempdir().unwrap();
        let png = |i: usize| IncomingAttachment { name: Some(format!("p{i}.png")), mime: Some("image/png".into()), data: Some("aGVsbG8=".into()), note: None };
        // Три пачки по 10 — как их грузит панель — и одно сообщение со ссылками на все 25.
        let mut urls = Vec::new();
        for batch in 0..3 {
            let list: Vec<_> = (0..10).map(|i| png(batch * 10 + i)).collect();
            urls.extend(save_attachments(tmp.path(), "mega", &list).unwrap().into_iter().map(|a| a.attachment.url));
        }
        let mut saved = load_uploaded(tmp.path(), "mega", &urls[..25]).unwrap();
        assert_eq!(saved.len(), 25);
        assert_eq!(saved[0].attachment.name, "p0.png");
        assert!(saved.iter().all(|a| a.inline.is_some()));
        cap_inline(&mut saved);
        assert_eq!(saved.iter().filter(|a| a.inline.is_some()).count(), MAX_INLINE_PER_MESSAGE);
        assert!(saved[24].attachment.note.as_deref().unwrap().contains("модель прочитает файл сама по пути"));
        // Чужой проект и выход из папки не грузятся.
        assert!(load_uploaded(tmp.path(), "other", &urls[..1]).is_err());
        assert!(load_uploaded(tmp.path(), "mega", &["/api/claude/uploads/mega/..%2Fx".into()]).is_err());
        assert!(load_uploaded(tmp.path(), "mega", &["/api/claude/uploads/mega/nope.png".into()]).is_err());
        // Задача доски с 25 картинками: первое сообщение агенту — 20 блоками, остальные путями.
        let paths: Vec<String> = load_uploaded(tmp.path(), "mega", &urls[..25]).unwrap().into_iter().map(|a| a.path).collect();
        let (images, shown) = files_for_message(tmp.path(), &paths);
        assert_eq!(images.len(), MAX_INLINE_PER_MESSAGE);
        assert_eq!(shown.len(), 25);
        assert!(shown[24].note.as_deref().unwrap().contains("прочитает"));
        assert!(shown[0].note.is_none());
    }

    #[test]
    fn file_limit_and_request_body() {
        let b64 = |n: usize| base64::engine::general_purpose::STANDARD.encode(vec![7u8; n]);
        let att = |name: &str, data: String| IncomingAttachment { name: Some(name.into()), mime: Some("application/octet-stream".into()), data: Some(data), note: None };
        assert_eq!(decode(&att("ok.bin", b64(MAX_FILE))).unwrap().1.len(), 50 * 1024 * 1024);
        let err = decode(&att("big.bin", b64(MAX_FILE + 1024 * 1024))).unwrap_err().to_string();
        assert_eq!(err, "Файл больше 50 МБ: big.bin");
        // Файл предельного размера в base64 с текстом влезает в одно тело, а десять таких — нет.
        assert!(MAX_BODY >= MAX_FILE.div_ceil(3) * 4 + 512 * 1024);
        const { assert!(MAX_BODY < 128 * 1024 * 1024 && MAX_BODY < MAX_FILES * MAX_FILE) };
    }

    #[test]
    fn inline_budget_sends_extra_images_by_path() {
        let tmp = tempfile::tempdir().unwrap();
        let mb = 1024 * 1024;
        let img = |name: &str, n: usize| IncomingAttachment {
            name: Some(name.into()),
            mime: Some("image/png".into()),
            data: Some(base64::engine::general_purpose::STANDARD.encode(vec![1u8; n])),
            note: None,
        };
        let text = IncomingAttachment { name: Some("log.txt".into()), mime: Some("text/plain".into()), data: Some("aGk=".into()), note: None };
        // 3 + 3 МБ — блоками; третья (9 МБ вместе) и 6-мегабайтная — путями; 1 МБ ещё влезает.
        let list = [img("a.png", 3 * mb), img("b.png", 3 * mb), img("c.png", 3 * mb), img("huge.png", 6 * mb), img("d.png", mb), text];
        let mut saved = save_attachments(tmp.path(), "mega", &list).unwrap();
        let urls: Vec<String> = saved.iter().map(|a| a.attachment.url.clone()).collect();
        cap_inline(&mut saved);
        let blocks = |s: &[SavedAttachment]| s.iter().map(|a| a.inline.is_some()).collect::<Vec<_>>();
        let expected = vec![true, true, false, false, true, false];
        assert_eq!(blocks(&saved), expected);
        let total: usize = saved.iter().filter_map(|a| a.inline.as_ref()).map(|i| i.data.len() / 4 * 3).sum();
        assert!(total <= MAX_INLINE_TOTAL);
        assert!(saved[2].attachment.note.as_deref().unwrap().contains("модель прочитает файл сама"));
        assert!(saved[3].attachment.note.as_deref().unwrap().contains("модель прочитает файл сама"));
        assert!(saved[0].attachment.note.is_none());
        // Неизображение — только путём, без пометки.
        assert!(saved[5].attachment.note.is_none() && !saved[5].attachment.image);
        assert!(attachment_lines(&saved).contains(&format!("[Вложение: log.txt — {}]", saved[5].path)));
        // Те же файлы заранее загруженными и первым сообщением агенту доски — тот же выбор.
        let mut loaded = load_uploaded(tmp.path(), "mega", &urls).unwrap();
        cap_inline(&mut loaded);
        assert_eq!(blocks(&loaded), expected);
        let paths: Vec<String> = loaded.iter().map(|a| a.path.clone()).collect();
        let (images, shown) = files_for_message(tmp.path(), &paths);
        assert_eq!(images.len(), 3);
        let notes = |v: Vec<Option<String>>| v.into_iter().map(|n| n.is_some()).collect::<Vec<_>>();
        assert_eq!(notes(shown.iter().map(|a| a.note.clone()).collect()), notes(loaded.iter().map(|a| a.attachment.note.clone()).collect()));
        assert_eq!(shown[2].note, loaded[2].attachment.note);
    }

    #[test]
    fn saves_and_restores() {
        let tmp = tempfile::tempdir().unwrap();
        let list = vec![IncomingAttachment { name: Some("../a b.png".into()), mime: Some("image/PNG".into()), data: Some("aGVsbG8=".into()), note: None }];
        let saved = save_attachments(tmp.path(), "mega", &list).unwrap();
        let s = &saved[0];
        assert_eq!(s.attachment.name, "a b.png");
        assert!(s.attachment.image);
        assert!(s.inline.is_some());
        assert_eq!(std::fs::read(&s.path).unwrap(), b"hello");
        assert!(s.path.ends_with("-a_b.png"));
        let line = attachment_lines(&saved);
        let c = ATTACH_LINE_RE.captures(&line).unwrap();
        let back = attachment_from_path(tmp.path(), &c[1], &c[2]).unwrap();
        assert_eq!(back.url, s.attachment.url);
        assert!(attachment_from_path(tmp.path(), "x", "/etc/passwd").is_none());
        let empty = vec![IncomingAttachment { name: Some("e".into()), mime: None, data: Some(String::new()), note: None }];
        assert!(save_attachments(tmp.path(), "mega", &empty).is_err());
    }

    #[test]
    fn saves_board_attachments() {
        let tmp = tempfile::tempdir().unwrap();
        let att = |name: &str, data: &str| IncomingAttachment { name: Some(name.into()), mime: Some("text/plain".into()), data: Some(data.into()), note: None };
        let paths = save_board_attachments(tmp.path(), "mega", &[att("../../журнал.log", "aGVsbG8="), att("журнал.log", "d29ybGQ="), att("a  b?.txt", "eA==")]).unwrap();
        assert_eq!(paths.len(), 3);
        let board = tmp.path().join("uploads").join("mega").join("board");
        for p in &paths {
            assert!(std::path::Path::new(p).starts_with(&board), "{p}");
        }
        assert!(paths[0].ends_with("/журнал.log"));
        assert!(paths[1].ends_with("/2-журнал.log"));
        assert!(paths[2].ends_with("/a_b_.txt"));
        assert_eq!(board_file_name(".."), "file");
        assert_eq!(board_file_name("a/b"), "a_b");
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"hello");
        assert_eq!(std::fs::read(&paths[1]).unwrap(), b"world");
        // Одна партия — одна папка.
        let parent = |p: &str| std::path::Path::new(p).parent().unwrap().to_path_buf();
        assert_eq!(parent(&paths[0]), parent(&paths[2]));
        assert!(save_board_attachments(tmp.path(), "mega", &[]).unwrap().is_empty());
        // Плохой файл в списке — ничего не пишем.
        let before = std::fs::read_dir(&board).unwrap().count();
        assert!(save_board_attachments(tmp.path(), "mega", &[att("ok.txt", "eA=="), att("empty", "")]).is_err());
        assert_eq!(std::fs::read_dir(&board).unwrap().count(), before);
        let many: Vec<_> = (0..11).map(|i| att(&format!("{i}"), "eA==")).collect();
        assert!(save_board_attachments(tmp.path(), "mega", &many).is_err());
    }

    #[test]
    fn attachments_block() {
        let paths = vec!["/d/uploads/mega/board/x/a.log".to_string(), "/d/uploads/mega/board/x/b.png".to_string()];
        assert_eq!(with_attachments_block("Починить\n", &paths), "Починить\n\nВложения:\n/d/uploads/mega/board/x/a.log\n/d/uploads/mega/board/x/b.png");
        assert_eq!(with_attachments_block("", &paths[..1]), "Вложения:\n/d/uploads/mega/board/x/a.log");
        assert_eq!(with_attachments_block("Цель", &[]), "Цель");
    }
}
