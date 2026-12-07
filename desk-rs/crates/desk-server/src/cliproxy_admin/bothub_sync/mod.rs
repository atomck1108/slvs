//! Свежие модели Bothub — сами в провайдера `bothub` CLIProxy (просьба владельца 22.11): при старте
//! панели, раз в [`EVERY`] и по кнопке «Синхронизировать сейчас».
//!
//! * Список Bothub — `GET <base-url>/models` с ключом провайдера (если `base-url` — прослойка панели
//!   `/relay/bothub/v1`, то прямо в `bothubUsage.upstream`). Ключ не пишется ни в журнал, ни в ответы.
//! * Что брать — общее правило «свежая и сильная» ([`crate::models::select`] с
//!   [`crate::models::BOTHUB`]): то же, что у Cursor, но Claude остаётся (через Bothub шелл работает).
//! * Ручные модели (нет в учёте панели или alias не равен имени) и закреплённые (цепочки запасных,
//!   `claude.models`, последние выбранные) не удаляются и не меняются; они входят в лимит 50.
//!   Удаляются только модели, которые панель сама добавила и которые правило больше не берёт.
//! * Bothub недоступен или отдал меньше [`MIN_MODELS`] моделей — список не меняется, ошибка в
//!   журнале и в состоянии синхронизации.
//! * Модели изображений — отдельный список со своим лимитом
//!   [`crate::models::IMAGE_LIMIT`] и своим учётом, лимит чата они не тратят. Что модель рисует,
//!   говорит каталог Bothub [`CATALOG_URL`] (поле `features`: `TEXT_TO_IMAGE`, см. [`kind_of`]).
//!   У провайдера такие модели с `image: true` — так CLIProxy пускает `bothub/<модель>` на
//!   `/v1/images/generations` и `/v1/images/edits`. Каталог недоступен — модели изображений не
//!   меняются, а чат отбирается по именам, как раньше.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::core::{redact, Ctx};
use super::mgmt::{self, Api, ProviderModel};
use crate::models::{select, select_images, Curation, BOTHUB, IMAGE_LIMIT};

mod connect;
mod ledger;
mod plan;
mod sync;
mod upstream;

pub use connect::*;
pub use ledger::*;
pub use plan::*;
pub use sync::*;
pub use upstream::*;

#[cfg(test)]
mod tests;

/// Имя провайдера в `openai-compatibility` конфига CLIProxy.
pub const PROVIDER: &str = "bothub";
/// Как часто сверяться с Bothub.
pub const EVERY: Duration = Duration::from_secs(6 * 3600);
/// Первая сверка после старта панели: CLIProxy успевает подняться.
const FIRST_DELAY: Duration = Duration::from_secs(60);
/// Меньше моделей в ответе — ответ странный, список не трогаем.
pub const MIN_MODELS: usize = 5;
const FILE: &str = "bothub-models-sync.json";
/// Каталог Bothub с модальностью моделей (`features`); `/v1/models` её не отдаёт.
pub const CATALOG_URL: &str = "https://bothub.chat/api/v2/model/list";

/// Фоновая сверка: через минуту после старта и дальше раз в [`EVERY`].
pub fn spawn(desk: &Arc<crate::desk::Desk>) -> tokio::task::JoinHandle<()> {
    let desk = desk.clone();
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_DELAY).await;
        let mut trigger = "start";
        loop {
            run(&desk, trigger, false).await;
            trigger = "schedule";
            tokio::time::sleep(EVERY).await;
        }
    })
}
