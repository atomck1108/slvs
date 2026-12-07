//! Граница между сервером панели и Claude-сессиями.
//!
//! Это всё, что `workspaCE/server/app.ts` (и `tasks.ts`, `work-tasks.ts`) берут из
//! `claude.ts`, `claude-store.ts` и `permission-rules.ts`. Сервер ходит к Claude только через
//! [`ClaudeBackend`] (`Arc<dyn ClaudeBackend>` в состоянии приложения), а сервисы панели, нужные
//! сессиям (шина событий, push, сброс кэша git, id доски agtx), получает реализация через
//! [`ClaudeHost`].
//!
//! # Кто что делает
//!
//! * Сервер (этот крейт) готовит всё «проектное»: [`SessionSetup`] (рабочая папка, доп. папки
//!   вместе с папкой вложений проекта, системный промпт, разрешённые/запрещённые инструменты,
//!   папка доски agtx — порт `projects.ts::claudeSetup`), [`ClaudeLaunch`] (CLIProxy: адрес и
//!   ключ — порт `cliproxy.ts`, бинарник и модель из конфига), сохраняет вложения на диск
//!   (`uploads.ts`) и собирает текст сообщения с `<desk-context>` и строками вложений.
//! * Реализация (крейт `desk-claude`, его пишет другой агент) запускает `claude`, разбирает
//!   поток сообщений в [`ChatItem`], держит карточки разрешений, «Разрешать всегда»
//!   (`permission-rules.ts`), список сессий `DATA_DIR/sessions.json` (`claude-store.ts`, формат
//!   файла тот же), историю из транскрипта, хук изоляции agtx и закрытие по простою (3 ч).
//!
//! # Как подключить настоящую реализацию
//!
//! `desk-server` зависит от `desk-claude`, а не наоборот, поэтому `desk-claude` не видит этих
//! типов. Есть два пути, оба без правок остального сервера:
//!
//! 1. в `desk-claude` своя модель (можно скопировать типы отсюда — JSON у них одинаковый), а в
//!    `desk-server/src/claude_impl.rs` — тонкий адаптер `impl ClaudeBackend for ...`, который
//!    переводит типы (хоть через `serde_json::to_value`/`from_value`);
//! 2. адаптер прямо реализует трейт, а `desk-claude` даёт только низкоуровневое (процесс
//!    `claude`, протокол stream-json).
//!
//! Подмена — одна строка в `main.rs`/`desk-app` (`backend = Arc::new(...)` вместо
//! [`StubBackend`]).
//!
//! # События
//!
//! [`ClaudeBackend::subscribe`] отдаёт поток [`SessionEvent`]; первым всегда идёт `snapshot`
//! (как `DeskSession.subscribe` в TS). Порядок важен (дельты текста). Подписка снимается, когда
//! получатель уничтожен — по числу живых подписчиков реализация решает, есть ли у сессии
//! открытая вкладка (закрытие по простою).
//!
//! Через [`ClaudeHost::emit`] реализация шлёт в `/api/events`:
//! * `{"type":"sessions-changed"}` — сессия создана/закрыта, появился `sdkSessionId`;
//! * `{"type":"tasks-changed","source":"claude","project":<id>}` — после каждого `result`
//!   (и вызывает [`ClaudeHost::invalidate_git`] перед этим).

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

pub use crate::types::{ChatAttachment, DeskEvent, PushMessage};

mod backend;
mod chat;
mod host;
mod setup;
mod state;
mod stub;

pub use backend::*;
pub use chat::*;
pub use host::*;
pub use setup::*;
pub use state::*;
pub use stub::*;

/// Для `serde(skip_serializing_if)`: нулевые счётчики в JSON не пишутся.
fn is_zero<T: Default + PartialEq>(n: &T) -> bool {
    *n == T::default()
}

#[cfg(test)]
mod tests;
