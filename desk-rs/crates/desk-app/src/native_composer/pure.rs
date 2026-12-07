//! Чистая логика без GTK: сигнал набора, высота, вставка, CSS, события странице.

use super::*;

/// Как часто поле напоминает странице «печатают» (`typing` → `noteTyping` в typing.ts): страница считает
/// набор идущим ещё 1,2 с после сигнала, так что раз в 200 мс хватает, а лишних вызовов JS нет.
pub const TYPING_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// Не чаще раза в `TYPING_EVERY`: сигнал набора странице на первом нажатии серии и дальше по интервалу.
#[derive(Default)]
pub struct TypingThrottle {
    last: Option<std::time::Instant>,
}

impl TypingThrottle {
    /// Нажатие в `now`: `true` — пора послать странице сигнал.
    pub fn hit(&mut self, now: std::time::Instant) -> bool {
        if self.last.is_some_and(|t| now.saturating_duration_since(t) < TYPING_EVERY) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// Высота поля по тексту: не меньше места страницы в одну строку и не больше предела.
pub fn fit_height(content: f64, min: f64, max: f64) -> f64 {
    let max = if max > 0.0 { max.max(min) } else { f64::INFINITY };
    content.max(min).min(max).round()
}

/// Enter: отправить (true) или отдать полю (перенос строки, подтверждение IME).
pub fn enter_submits(shift: bool, alt: bool, preedit: bool) -> bool {
    !shift && !alt && !preedit
}

/// Типы буфера обмена, при которых Ctrl+V — это вложения (как `classifyPaste` страницы): картинка или
/// список файлов без обычного текста. Файлы и картинку читает страница командой `read_clipboard`.
pub fn paste_is_files(targets: &[String]) -> bool {
    const FILE_LISTS: [&str; 3] = ["text/uri-list", "x-special/gnome-copied-files", "application/x-kde-cutselection"];
    let image = targets.iter().any(|t| t.starts_with("image/"));
    let list = targets.iter().any(|t| FILE_LISTS.contains(&t.as_str()));
    let text = targets.iter().any(|t| t == "text/plain" || t == "UTF8_STRING" || t.starts_with("text/plain;"));
    image || (list && !text) || targets.iter().any(|t| t == "x-special/gnome-copied-files")
}

/// Брошенные на поле файлы: только ссылки `file://` (текст и ссылки http поле вставит само).
pub fn file_uris(uris: &[String], text: Option<&str>) -> Vec<String> {
    let mut list: Vec<String> = uris.iter().map(|u| u.trim().to_string()).filter(|u| !u.is_empty()).collect();
    if list.is_empty() {
        if let Some(t) = text.map(str::trim).filter(|t| t.starts_with("file://")) {
            list = t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        }
    }
    if !list.is_empty() && list.iter().all(|u| u.starts_with("file://")) {
        list
    } else {
        Vec::new()
    }
}

/// Шрифт из CSS страницы для GTK: имена семейств; `system-ui`, `-apple-system` и `var()` GTK не знает.
pub fn font_family(css: &str) -> String {
    let names: Vec<String> = css
        .split(',')
        .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with('-') && !s.contains('(') && s != "system-ui" && s != "ui-sans-serif")
        .filter(|s| s.chars().all(|c| c.is_alphanumeric() || " -_.".contains(c)))
        .collect();
    if names.is_empty() {
        return "sans-serif".into();
    }
    names.into_iter().map(|n| if n.contains(' ') { format!("\"{n}\"") } else { n }).collect::<Vec<_>>().join(", ")
}

/// Цвет из вычисленного стиля (`rgb(…)`, `rgba(…)`, `#…`); иное — None (в CSS GTK не попадёт).
pub fn css_color(c: &str) -> Option<String> {
    let c = c.trim();
    let ok_fn = (c.starts_with("rgb(") || c.starts_with("rgba(")) && c.ends_with(')') && c.chars().all(|ch| ch.is_ascii_digit() || " ,.%()rgba/".contains(ch));
    let ok_hex = c.starts_with('#') && c.len() <= 9 && c[1..].chars().all(|ch| ch.is_ascii_hexdigit());
    (ok_fn || ok_hex).then(|| c.to_string())
}

/// CSS поля: прозрачный фон (рамку и подсказку рисует страница), шрифт и цвета страницы.
pub fn field_css(class: &str, s: &Style, zoom: f64) -> String {
    let mut text = String::new();
    if let Some(c) = css_color(&s.color) {
        text += &format!("color: {c}; ");
    }
    if let Some(c) = css_color(&s.caret).or_else(|| css_color(&s.color)) {
        text += &format!("caret-color: {c}; ");
    }
    let size = if s.font_size > 0.0 { s.font_size } else { 14.0 } * zoom;
    let weight = s.font_weight.trim();
    let weight = if !weight.is_empty() && weight.chars().all(|c| c.is_ascii_digit()) { weight } else { "normal" };
    let mut sel = String::new();
    if let Some(c) = css_color(&s.selection) {
        sel += &format!("background-color: {c}; ");
    }
    if let Some(c) = css_color(&s.selection_color) {
        sel += &format!("color: {c}; ");
    }
    format!(
        "scrolledwindow.{class}, scrolledwindow.{class} undershoot, scrolledwindow.{class} overshoot {{ background: none; border: none; box-shadow: none; }}\n\
         textview.{class}, textview.{class} text {{ background: none; background-color: transparent; {text}font-family: {}; font-size: {size:.2}px; font-weight: {weight}; }}\n\
         textview.{class} text selection {{ {sel}}}\n",
        font_family(&s.font_family)
    )
}

/// Событие странице: строка JS для `run_javascript`.
pub fn event_js(id: &str, t: &str, extra: Value) -> String {
    let mut v = json!({ "id": id, "t": t });
    if let (Some(o), Value::Object(e)) = (v.as_object_mut(), extra) {
        o.extend(e);
    }
    format!("window.__slvsNative&&window.__slvsNative({v})")
}
