//! Сообщение пользователя, собранное панелью (`UserInput`), и склейка нескольких сообщений в одно.

use super::*;

/// Сообщение пользователя, уже собранное панелью.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserInput {
    /// Что показать в ленте: текст без контекста и строк вложений.
    pub display_text: String,
    /// Был ли приложен `<desk-context>`.
    pub with_context: bool,
    /// Что получит модель: `[context, text, строки вложений]` через пустую строку.
    pub prompt: String,
    /// Картинки до 5 МБ — ещё и блоками `image` после текста.
    pub images: Vec<InlineImage>,
    pub attachments: Vec<ChatAttachment>,
}

impl UserInput {
    /// Собирает сообщение, как `DeskSession.send` в TS.
    pub fn build(text: &str, context: Option<&str>, attachments: &[SavedAttachment]) -> UserInput {
        let lines = attachment_lines(attachments);
        let prompt = [context.unwrap_or(""), text, &lines].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
        UserInput {
            display_text: text.to_string(),
            with_context: context.is_some(),
            prompt,
            images: attachments.iter().filter_map(|a| a.inline.clone()).collect(),
            attachments: attachments.iter().map(SavedAttachment::chat).collect(),
        }
    }

    /// `content` сообщения для CLI: строка или блоки text + image.
    pub fn content(&self) -> Value {
        if self.images.is_empty() {
            return Value::String(self.prompt.clone());
        }
        let mut blocks = vec![json!({ "type": "text", "text": self.prompt })];
        blocks.extend(
            self.images.iter().map(|i| json!({ "type": "image", "source": { "type": "base64", "media_type": i.mime, "data": i.data } })),
        );
        Value::Array(blocks)
    }
}

/// Несколько сообщений одним: текст через пустую строку, картинки подряд.
pub(super) fn merge_inputs<'a>(inputs: impl IntoIterator<Item = &'a UserInput>) -> UserInput {
    let mut out = UserInput::default();
    let mut prompts = Vec::new();
    for i in inputs {
        if !i.prompt.is_empty() {
            prompts.push(i.prompt.clone());
        }
        out.images.extend(i.images.iter().cloned());
        out.attachments.extend(i.attachments.iter().cloned());
    }
    out.prompt = prompts.join("\n\n");
    out
}
