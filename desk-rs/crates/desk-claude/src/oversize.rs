//! Запрос слишком большой для провайдера: разговор целиком не пролезает в запрос.
//!
//! После перезапуска панели сессия продолжается с `--resume`, и Claude Code отправляет весь
//! транскрипт (с картинками base64 и выводом инструментов). Плагин Cursor в CLIProxy принимает
//! запрос не больше 4 МиБ («executor envelope exceeds 4 MiB» → 400), у других провайдеров —
//! «request too large» / 413 / «context_length_exceeded» / «prompt is too long». Повторять тот же
//! запрос бесполезно: нужен новый разговор с передачей дел (`desk-server/src/failover.rs`), а до
//! `--resume` — оценка размера (`preflight`): большой разговор сразу начинается заново.

use std::io::BufRead;
use std::path::Path;

/// Предел запроса Cursor в CLIProxy по умолчанию (байт).
pub const CURSOR_REQUEST_LIMIT: u64 = 4 * 1024 * 1024;

/// Доля предела, после которой `--resume` не пробуется (проценты).
pub const PREFLIGHT_PCT: u64 = 70;

/// Ошибка API — «запрос слишком большой» (не повод менять модель сразу: сначала новый разговор).
pub fn too_large(text: &str, status: Option<i64>) -> bool {
    let t = text.to_ascii_lowercase();
    status == Some(413)
        || t.contains("executor envelope exceeds")
        || t.contains("envelope exceeds")
        || t.contains("request too large")
        || t.contains("request_too_large")
        || t.contains("request entity too large")
        || t.contains("payload too large")
        || t.contains("context_length_exceeded")
        || t.contains("prompt is too long")
        || t.contains("maximum context length")
        || t.contains("context window exceeds")
        || t.contains(" 413 ")
        || t.contains("error: 413")
        || t.contains("status 413")
}

/// Провайдер по тексту ошибки «слишком большой»: «executor envelope» — плагин Cursor.
pub fn provider_of(text: &str, model: Option<&str>) -> &'static str {
    let t = text.to_ascii_lowercase();
    if t.contains("executor envelope") || t.contains("providers=cursor") || t.contains("model=cursor/") {
        return "cursor";
    }
    if t.contains("bothub") {
        return "bothub";
    }
    crate::exhaustion::route_of(model)
}

/// «запрос слишком большой для Cursor».
pub fn reason(provider: &str) -> String {
    format!("запрос слишком большой для {}", crate::exhaustion::route_label(provider))
}

/// Пределы запроса и окна моделей для проверки перед `--resume`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextLimits {
    /// Маршрут (`cursor`, `bothub`, `claude`, `other`) или часть id модели → предел запроса, байт.
    pub request_limits: Vec<(String, u64)>,
    /// Окна моделей сверх встроенной таблицы (часть id → токены).
    pub context_windows: Vec<(String, u64)>,
    /// Проверять перед `--resume` (выключить — `0` в `preflightPct`).
    pub preflight_pct: u64,
    /// Бюджет выжимки прежнего разговора в передаче дел, токены (`handoffTokens`; 0 — без выжимки).
    pub handoff_tokens: u64,
}

impl Default for ContextLimits {
    fn default() -> Self {
        ContextLimits { request_limits: vec![("cursor".into(), CURSOR_REQUEST_LIMIT)], context_windows: vec![], preflight_pct: PREFLIGHT_PCT, handoff_tokens: crate::digest::DEFAULT_TOKENS }
    }
}

impl ContextLimits {
    /// Предел запроса модели (байт): сначала по части id, потом по маршруту.
    pub fn request_limit(&self, model: Option<&str>) -> Option<u64> {
        let m = model.unwrap_or("").to_ascii_lowercase();
        let route = crate::exhaustion::route_of(model);
        self.request_limits
            .iter()
            .filter(|(k, _)| k.contains('/') || k.contains('-'))
            .filter(|(k, _)| m.contains(k.as_str()))
            .max_by_key(|(k, _)| k.len())
            .or_else(|| self.request_limits.iter().find(|(k, _)| k == route))
            .map(|(_, n)| *n)
            .filter(|n| *n > 0)
    }

    pub fn context_window(&self, model: Option<&str>) -> Option<u64> {
        let m = model.unwrap_or("").to_ascii_lowercase();
        if m.is_empty() {
            return None;
        }
        if let Some((_, n)) = self.context_windows.iter().filter(|(k, _)| m.contains(k.as_str())).max_by_key(|(k, _)| k.len()) {
            return Some(*n);
        }
        default_context_window(&m)
    }

    /// Почему не продолжать разговор `--resume` на модели `model`: `None` — продолжать.
    pub fn preflight(&self, model: Option<&str>, size: &TranscriptSize) -> Option<String> {
        if self.preflight_pct == 0 {
            return None;
        }
        if let Some(cap) = self.request_limit(model) {
            if size.bytes * 100 > cap * self.preflight_pct {
                return Some(format!(
                    "разговор ~{} больше {} % предела запроса {} ({})",
                    mib(size.bytes),
                    self.preflight_pct,
                    crate::exhaustion::route_label(crate::exhaustion::route_of(model)),
                    mib(cap)
                ));
            }
        }
        if let Some(w) = self.context_window(model) {
            if size.tokens() > w {
                return Some(format!("разговор ~{} тыс. токенов больше окна модели ({} тыс.)", size.tokens() / 1000, w / 1000));
            }
        }
        None
    }
}

fn mib(n: u64) -> String {
    format!("{:.1} МБ", n as f64 / (1024.0 * 1024.0)).replace('.', ",")
}

/// Размер того, что CLI отправит после `--resume`: строки транскрипта после последнего сжатия.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TranscriptSize {
    /// Байт (с картинками base64).
    pub bytes: u64,
    /// Из них — данные картинок base64.
    pub image_bytes: u64,
}

impl TranscriptSize {
    /// Оценка токенов без картинок (≈ 4 байта на токен) плюс ~1600 токенов на картинку (~1 МБ).
    pub fn tokens(&self) -> u64 {
        self.bytes.saturating_sub(self.image_bytes) / 4 + self.image_bytes / 650
    }
}

/// Байты данных base64 картинок в строке JSON (`"type":"base64", … "data":"…"`).
fn base64_bytes(line: &str) -> u64 {
    let mut total = 0u64;
    let mut rest = line;
    while let Some(i) = rest.find("\"base64\"") {
        rest = &rest[i + 8..];
        let Some(j) = rest.find("\"data\":\"") else { break };
        // Поле data в том же блоке источника: недалеко от "base64".
        if j > 200 {
            continue;
        }
        let from = &rest[j + 8..];
        let n = from.find('"').unwrap_or(from.len());
        total += n as u64;
        rest = &from[n..];
    }
    total
}

/// Размер активной части транскрипта (после последнего `compact_boundary`).
pub fn transcript_size(path: &Path) -> Option<TranscriptSize> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file);
    let mut size = TranscriptSize::default();
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(n) => {
                if line.contains("\"compact_boundary\"") {
                    size = TranscriptSize::default();
                    continue;
                }
                size.bytes += n as u64;
                size.image_bytes += base64_bytes(&line);
            }
            Err(_) => break,
        }
    }
    Some(size)
}

/// Заголовок раздела выжимки в блоке передачи дел (обычный чат, куратор, агент задачи).
pub const TURNS_HEADING: &str = "## Последние ходы разговора";

/// Блок передачи дел для нового разговора обычного чата: что случилось, где прежняя часть,
/// выжимка ходов прежнего разговора в пределах `budget_tokens` (вложения — именами, без base64).
pub fn handoff_text(prev_sdk: Option<&str>, why: &str, items: &[crate::types::ChatItem], budget_tokens: u64) -> String {
    let mut out = format!(
        "{}\nThe conversation was restarted: {why}. The previous part{} is saved and opens in old chats; the latest turns are below. Continue from where you stopped.\n",
        crate::injected::HANDOFF_OPEN,
        prev_sdk.map(|s| format!(" ({s})")).unwrap_or_default()
    );
    if let Some(d) = crate::digest::digest(&crate::digest::turns(items), budget_tokens, None) {
        out.push_str(&format!("{TURNS_HEADING}\n{d}\n"));
    }
    out.push_str(crate::injected::HANDOFF_CLOSE);
    out
}

/// Встроенная таблица окон (по документации провайдеров на ноябрь 2026; уточняется `contextWindows`).
pub fn default_context_window(model: &str) -> Option<u64> {
    let m = model.to_ascii_lowercase();
    let base = m.rsplit('/').next().unwrap_or(&m);
    if m.contains("[1m]") || base.ends_with("-1m") {
        return Some(1_000_000);
    }
    let table: [(&str, u64); 16] = [
        ("claude", 200_000),
        ("opus", 200_000),
        ("sonnet", 200_000),
        ("haiku", 200_000),
        ("fable", 200_000),
        ("gpt-5", 400_000),
        ("gpt-4.1", 1_000_000),
        ("gpt-4o", 128_000),
        ("o3", 200_000),
        ("o4", 200_000),
        ("gemini", 1_000_000),
        ("grok-4", 256_000),
        ("grok", 131_072),
        ("kimi", 256_000),
        ("qwen", 262_144),
        ("deepseek", 128_000),
    ];
    table.iter().find(|(k, _)| base.starts_with(k) || base.contains(&format!("-{k}"))).map(|(_, n)| *n).or_else(|| {
        ["glm", "llama", "mistral", "codestral"].iter().any(|k| base.contains(k)).then_some(128_000)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_large_errors() {
        for (t, s) in [
            ("API Error: 400 executor envelope exceeds 4 MiB", None),
            ("413 Request Entity Too Large", Some(413)),
            ("request too large for model", None),
            ("{\"error\":{\"code\":\"context_length_exceeded\"}}", None),
            ("prompt is too long: 230000 tokens > 200000 maximum", None),
            ("This model's maximum context length is 128000 tokens", None),
        ] {
            assert!(too_large(t, s), "{t}");
        }
        for t in ["API Error: 429 rate_limit", "model not supported", "Stream idle timeout"] {
            assert!(!too_large(t, None), "{t}");
        }
        assert_eq!(provider_of("API Error: 400 executor envelope exceeds 4 MiB", Some("opus")), "cursor");
        assert_eq!(provider_of("prompt is too long", Some("gpt-5")), "other");
        assert_eq!(reason("cursor"), "запрос слишком большой для Cursor");
    }

    #[test]
    fn preflight_by_cap_and_window() {
        let l = ContextLimits::default();
        let big = TranscriptSize { bytes: 3 * 1024 * 1024, image_bytes: 2_800_000 };
        assert!(l.preflight(Some("cursor/claude-4.5-sonnet"), &big).unwrap().contains("Cursor"));
        // У Claude предела запроса нет, а по токенам (без картинок) 3 МБ влезают.
        assert_eq!(l.preflight(Some("opus"), &big), None);
        let small = TranscriptSize { bytes: 1024 * 1024, image_bytes: 0 };
        assert_eq!(l.preflight(Some("cursor/gpt-5"), &small), None);
        // Окно gpt-4o 128k: 1 МБ текста ≈ 262k токенов.
        assert!(l.preflight(Some("gpt-4o"), &small).unwrap().contains("окна"));
        let off = ContextLimits { preflight_pct: 0, ..Default::default() };
        assert_eq!(off.preflight(Some("cursor/gpt-5"), &big), None);
        let per_model = ContextLimits { request_limits: vec![("cursor/gpt-5".into(), 10 * 1024 * 1024), ("cursor".into(), 1024)], ..Default::default() };
        assert_eq!(per_model.request_limit(Some("cursor/gpt-5")), Some(10 * 1024 * 1024));
        assert_eq!(per_model.request_limit(Some("cursor/claude-4.5-sonnet")), Some(1024));
    }

    #[test]
    fn transcript_after_last_compact_counts_images() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let img = "A".repeat(5000);
        let text = format!(
            "{{\"type\":\"user\",\"message\":{{\"content\":\"old {}\"}}}}\n{{\"type\":\"system\",\"subtype\":\"compact_boundary\"}}\n{{\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"image\",\"source\":{{\"type\":\"base64\",\"media_type\":\"image/png\",\"data\":\"{img}\"}}}}]}}}}\n",
            "x".repeat(100_000)
        );
        std::fs::write(&p, text).unwrap();
        let s = transcript_size(&p).unwrap();
        assert!(s.bytes > 5000 && s.bytes < 6000, "{s:?}");
        assert_eq!(s.image_bytes, 5000);
    }

    #[test]
    fn handoff_has_file_names_not_images() {
        use crate::types::{ChatAttachment, ChatItem};
        let user = |id: &str, text: &str, files: Option<Vec<ChatAttachment>>| ChatItem::User { id: id.into(), ts: "2026-12-02T10:00:00Z".into(), text: text.into(), with_context: false, attachments: files, queued: None };
        let items = vec![
            user("1", "посмотри скрин", Some(vec![ChatAttachment { name: "shot.png".into(), image: true, url: "/data/uploads/p/shot.png".into(), note: None }])),
            ChatItem::Assistant { id: "a".into(), ts: "t".into(), text: "Вижу ошибку.".into(), streaming: false, parent_id: None },
            user("2", "заполни план и продолжи работу", None),
        ];
        let h = handoff_text(Some("sdk-1"), "запрос слишком большой для Cursor", &items, 16_000);
        assert!(h.starts_with("[S.L.V.S. — передача дел]"));
        assert!(h.contains(TURNS_HEADING) && h.contains("sdk-1") && h.contains("shot.png") && h.contains("заполни план"));
        assert!(!h.contains("base64"));
        assert!(h.find("посмотри").unwrap() < h.find("заполни").unwrap());
    }
}
