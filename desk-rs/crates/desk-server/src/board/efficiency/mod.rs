//! Экономия вызовов: сколько ходов модели уходит впустую. Каждый вызов инструмента — целый ход
//! модели (контекст перечитывается, с кэшем дешевле, но не даром, плюс выходные токены), поэтому
//! одиночные вызовы подряд, которые можно было отправить вместе, и цепочки мелких команд shell
//! множат расход.
//!
//! Источник — транскрипт Claude Code (`~/.claude/projects/<папка>/<sdk id>.jsonl`): в нём у каждого
//! ответа модели id сообщения (по нему видно, какие вызовы ушли вместе), модель и токены, а у
//! результатов — размер. Чистые функции: [`parse`] → [`Response`], [`analyze`] → [`Stats`],
//! [`detect`] → [`Pattern`] для подсказки на лету.
//!
//! Что считается лишним (каждый вызов — не больше одного раза, в этом порядке):
//! - **повтор** — тот же вызов (ключ `desk_claude::loop_guard::tool_key`) без правок между ними в
//!   пределах [`REPEAT_WINDOW`] вызовов одного хода;
//! - **цепочка shell** — простые команды (`ls`, `cat`, `grep`, `git status` …) одиночными ответами
//!   подряд: всё после первой можно было объединить в одну команду;
//! - **по одному** — от [`SERIAL_MIN`] ответов подряд ровно с одним вызовом-чтением: всё после
//!   первого — оценка сверху (часть чтений зависит от предыдущего результата).
//!
//! Ещё отдельно: чтение большого файла целиком (без offset/limit) и большие результаты.
//!
//! Подсказка на лету ([`nudge`]): в следующее сообщение панели этой сессии (фаза, ответ куратора,
//! заметка куратору) — одна строка, не чаще раза в [`NUDGE_EVERY_TURNS`] ходов; системный промпт
//! не меняется, ход не прерывается. Настройка проекта `efficiencyNudges` (по умолчанию включено).

#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::path::PathBuf;

#[cfg(test)]
use serde_json::Value;

mod nudge;
mod parse;
mod routes;
mod stats;
mod summary;
#[cfg(test)]
mod tests;
mod waste;

pub use nudge::{decide, detect, enabled, nudge, Pattern, LIVE_KEY, NUDGE_BASH, NUDGE_EVERY_TURNS, NUDGE_REPEAT, NUDGE_SERIAL};
pub use parse::{may_edit, parse, trivial_command, Call, Response};
pub use routes::routes;
pub use stats::{analyze, with_route, Analysis, Example, Stats, BIG_OUTPUT_CHARS, NO_PARALLEL_MIN, WHOLE_READ_CHARS};
pub use summary::{analyze_sessions, apply_factors, apply_prompt, prompt_override, real_factors, Sess, OVERRIDES_KEY};
pub(super) use summary::task_sessions;
pub use waste::{can_batch, learn_parallel, mark, Waste, REPEAT_WINDOW, SERIAL_MIN};
