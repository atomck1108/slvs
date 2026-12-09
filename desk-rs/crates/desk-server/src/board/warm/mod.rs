//! Тёплая сборка в worktree задач: новый worktree не начинает сборку с нуля.
//!
//! По файлам репозитория узнаётся, что в нём собирается ([`detect`]): Rust (`Cargo.toml`), Node
//! (`package.json`), Godot (`project.godot`) — в корне или в папке первого уровня. Дальше
//! ([`prepare_worktree`]), пока агент ещё не запущен:
//! * **Rust** — свой `CARGO_TARGET_DIR` у задачи: `DATA_DIR/cache/<проект>/<репозиторий>/tasks/<worktree>/target`,
//!   засеянный копией (`cp --reflink=auto`) из `target` основного дерева или из «базы» репозитория
//!   (target прошлой задачи). Общий target у параллельных задач ждал бы один замок cargo и гонял бы
//!   артефакты веток туда-сюда, поэтому у каждой задачи свой. Зависимости из реестра в копии свежие;
//!   сборки крейтов самого репозитория из копии убираются ([`drop_local_units`]): в них вшиты пути
//!   чужого каталога (`CARGO_BIN_EXE_*`, `CARGO_MANIFEST_DIR`), а cargo по mtime счёл бы их свежими;
//! * **Node** — копия `node_modules` из основного дерева (только если git его игнорирует);
//! * **Godot** — копия `.godot` (кэш импорта), чтобы первый импорт не был полным.
//!
//! Переменные окружения уходят в окружение сессии агента (`SessionSetup::env`). Свои команды подготовки
//! (`prepareCommands`) панель выполняет один раз на worktree с таймаутом, до запуска агента. Игнорируемые
//! файлы основной копии (конфиги, `.env`) и установка зависимостей при смене lock-файла — `worktreeSetup` ([`setup`]).
//!
//! Настройки — в записи проекта (`projects.json`, страница «Настройки проекта»), действуют без перезапуска:
//! `warmBuild: "auto" | "off"` (по умолчанию `auto`: только окружение и копии кэшей), `prepareCommands: [..]`,
//! `prepareTimeoutSecs` (600), `warmCacheMaxGb` (20). Без reflink копия больше свободного места в пределе
//! не делается. Когда worktree убирают, target задачи становится «базой» репозитория, а кэш проекта
//! ужимается до предела ([`on_worktree_removed`]); весь кэш панели — до общего потолка `disk.rs`
//! ([`enforce_cache_cap`]: копии Running/Review и базы не трогаются). Отмена задачи убирает её target.

mod cache;
mod fsutil;
mod node;
mod pkg;
mod plan;
mod prepare;
mod settings;
pub(crate) mod setup;
mod status;
mod target;
#[cfg(test)]
mod tests;

// Пути `super::…` в подмодулях ведут сюда: те же имена, что были, пока это был один файл.
use super::{dir_name, gitops, store, Warmup};

pub use cache::{cache_keep, enforce_cache_cap, on_task_cancelled, on_task_closed, on_worktree_removed, CacheKeep, CapReport};
pub use fsutil::{dir_size, reflink_supported};
pub use node::{node_way, offline_install, NodeUnit, NodeWay};
pub use pkg::{package_managers, pkg_cache_env, tool_cache_dir, PKG_CACHES};
pub use plan::{detect, plan, repo_cache, Kind, Plan, Unit};
pub use prepare::{execute, prepare_worktree, run_prepare};
pub use settings::{settings, WarmSettings, LIVE_KEYS};
pub use setup::{install_needed, safe_rel, setup_for, WorktreeSetup};
pub use status::{routes, status};
pub use target::{drop_local_units, drop_target};
