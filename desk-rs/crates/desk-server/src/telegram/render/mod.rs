//! Карточка «Ждут решения» → сообщение Telegram (HTML) и кнопки. Чистые функции, без сети.
//!
//! Сообщение о запросе отвечает на четыре вопроса владельца: кто спрашивает (проект, задача #N
//! с названием и фазой или куратор), что агент сейчас делает, что именно он просит (команда целиком
//! в блоке кода, файл и правка, адрес) и почему спрашивают владельца (вне папки проекта, опасное,
//! куратор передал). Вопросы агента (`AskUserQuestion`) — целиком, все варианты с описаниями и
//! кнопками. Длинное ужимается под лимит Telegram (4096 знаков видимого текста) по строкам и
//! словам, с пометкой «ещё N зн. — целиком в панели». Секреты скрываются до экранирования.
//!
//! Кнопки берутся у push на телефон ([`crate::approvals::push_new_payload`]): новый вид карточки с
//! кнопками `allow` / `deny` / `allow_always` сразу работает и здесь. Свои кнопки — только там, где
//! Telegram умеет больше: подтверждение опасного, «Нужны решения» по вопросам, «Прочитано» у отчёта,
//! варианты ответа на вопрос агента.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::approvals::{Approval, ApprovalKind, ApprovalState};
use crate::board::decisions::{Question, Target};

mod ask;
mod assemble;
mod card;
mod markdown;
mod mask;
mod tool;
mod update;

#[cfg(test)]
mod tests;

pub use ask::{answers_of, questions, AskQ};
pub use card::{render, resolved_line};
pub use markdown::{chunks, md_html};
pub use mask::mask;
pub use update::{note, short, update_card, update_done, update_failed, with_line, UPDATE_COMMITS};

use assemble::{assemble, blank, Part};
use ask::question_parts;
use tool::{str_in, tool_body};
use Part::{Code, Line, Long};

/// Что делает кнопка. В `callback_data` уходит не это, а короткий случайный токен (`super::Tokens`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Act {
    /// Решение карточки: `allow`, `deny`, `allow_always` — как у кнопок панели.
    Decide(String, String),
    /// Опасное: первое нажатие «Разрешить» — спросить «Точно разрешить?».
    Confirm(String),
    /// «Отмена» подтверждения.
    Cancel(String),
    /// Вопрос карточки «Нужны решения»: разрешить или отклонить.
    Answer(String, String),
    /// Вопрос, на который отвечают текстом: попросить ответ сообщением.
    Reply(String),
    /// Вопрос агента: вариант `.2` вопроса `.1` карточки `.0`.
    Pick(String, usize, usize),
    /// Вопрос агента: свой ответ текстом на вопрос `.1`.
    Custom(String, usize),
    /// Вопрос агента: отправить выбранное (есть вопрос с несколькими вариантами).
    Submit(String),
    /// Карточка новой версии: «Обновить» (тот же `Updater::apply`, что у панели).
    Update,
    /// Карточка новой версии: «Позже».
    Later,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// Текст для `parse_mode: HTML`.
    pub text: String,
    pub rows: Vec<Vec<(String, Act)>>,
}

/// Опасные запросы из Telegram: со вторым нажатием (по умолчанию) или только «Отклонить».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DangerMode {
    #[default]
    Confirm,
    Off,
}

/// Выбранные ответы на вопросы агента: номер вопроса → метки вариантов или свой текст.
pub type Picks = BTreeMap<usize, Vec<String>>;

/// Лимит Telegram на текст сообщения (после разбора разметки), в единицах UTF-16.
pub const LIMIT: usize = 4096;
/// Сколько занимаем сами: запас на итог «✓ Разрешено (в Telegram)», дописываемый после решения.
const BUDGET: usize = 3900;

fn clip(s: &str, n: usize) -> String {
    crate::approvals::clip_words(s, n)
}

/// Длина видимого текста так, как её считает Telegram.
pub fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Экранирование для `parse_mode: HTML`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// Видимый текст сообщения: без тегов, с раскрытыми `&lt;` `&gt;` `&amp;` (для проверки лимита).
pub fn visible(html: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?[a-z]+[^>]*>").unwrap());
    let text = TAG.replace_all(html, "");
    let mut out = String::with_capacity(text.len());
    let mut rest = &*text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let (ch, len) = match rest {
            r if r.starts_with("&lt;") => ('<', 4),
            r if r.starts_with("&gt;") => ('>', 4),
            r if r.starts_with("&amp;") => ('&', 5),
            _ => ('&', 1),
        };
        out.push(ch);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// Ужать длинный текст до `n` единиц: по строке или слову, с пометкой, сколько не вошло.
fn shrink(s: &str, n: usize) -> String {
    if units(s) <= n {
        return s.to_string();
    }
    let keep = n.saturating_sub(48).max(40);
    let mut head = String::new();
    let mut used = 0;
    for c in s.chars() {
        used += c.len_utf16();
        if used > keep {
            break;
        }
        head.push(c);
    }
    let far = head.len() * 2 / 3;
    let cut = match (head.rfind('\n'), head.rfind(char::is_whitespace)) {
        (Some(i), _) if i >= far => &head[..i],
        (_, Some(i)) if i >= far => &head[..i],
        _ => head.as_str(),
    };
    let cut = cut.trim_end();
    let left = s.chars().count() - cut.chars().count();
    format!("{cut}\n… ещё {left} зн. — целиком в панели")
}
