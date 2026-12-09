//! Команды страницы и стиль поля.

use super::*;

/// Прямоугольник места под поле в CSS-пикселях страницы (от левого верхнего угла окна страницы).
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Вид текста — из вычисленного стиля `<textarea>` страницы.
#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Style {
    pub font_family: String,
    pub font_size: f64,
    pub font_weight: String,
    pub line_height: f64,
    pub color: String,
    pub caret: String,
    pub selection: String,
    pub selection_color: String,
    /// Отступ текста от края места (padding + рамка), CSS px: верх, право, низ, лево.
    pub padding: [f64; 4],
    pub min_height: f64,
    pub max_height: f64,
}

/// Команда страницы.
#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    /// Создать поле `id` (страница и раньше создавала — пересоздаётся).
    Open { id: String, rect: Rect, style: Style, #[serde(default)] text: String },
    #[serde(rename_all = "camelCase")]
    Update {
        id: String,
        rect: Option<Rect>,
        style: Option<Style>,
        visible: Option<bool>,
        disabled: Option<bool>,
        /// Есть вложения: Enter отправляет и пустое поле.
        can_send_empty: Option<bool>,
    },
    SetText { id: String, text: String },
    /// Вернуть текст неотправленного сообщения — только если поле пусто (человек уже не начал новое).
    Restore { id: String, text: String },
    Insert { id: String, text: String },
    /// Забрать текст (кнопка «Отправить»): поле очищается.
    Take { id: String },
    /// Текст поля без очистки (черновик чата: страница хранит его между сессиями и перезагрузками).
    Text { id: String },
    Focus { id: String },
    /// Выделить [start, end) в символах — если текст всё ещё `text` (ответ на Ctrl+W).
    Select { id: String, start: i32, end: i32, text: String },
    /// Убрать поле; ответ — его текст (последний черновик).
    Close { id: String },
}
