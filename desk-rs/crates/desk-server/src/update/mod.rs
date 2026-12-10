//! Обновление S.L.V.S. из клона исходников: проверка новых коммитов, сборка и переустановка
//! кнопкой из интерфейса. Готовые сборки (DMG, установщик Windows, пакет Arch, Scoop, Homebrew) —
//! из релизов публичного зеркала: `release.rs` (вид установки, GitHub, версии, sha256) и `binary.rs`
//! (скачивание, установка, перезапуск).
//!
//! * `desk-rs/scripts/install-linux.sh` пишет `DATA_DIR/install.json`: клон, ветка, коммит сборки.
//!   Без этого файла — готовая сборка ([`InstallKind`]); сборка из `target/` и прочее — молчит.
//! * Проверка: `git fetch origin <ветка>` в клоне и сравнение установленного коммита с
//!   `origin/<ветка>` («новое в origin») и с HEAD клона («локальные изменения, не установлены»: их
//!   вливает в клон доска, когда S.L.V.S. — её проект, `board/selfproj.rs`) — при старте, раз в 30
//!   минут, после слияния задачи в клон и по `POST /api/update/check`.
//! * Обновление: своих коммитов нет — origin вливается в клон fast-forward (никогда rebase/reset).
//!   Свои коммиты есть, а origin ушёл вперёд — рабочее дерево клона не трогается: заводится задача
//!   доски «Обновление до …» со слиянием в её worktree (`merge_task.rs`), ставится влитое потом той
//!   же кнопкой. Затем
//!   `install-linux.sh` собирает HEAD клона в отдельной сессии (`setsid -f`),
//!   вывод — в `DATA_DIR/logs/update-*.log`. Скрипт (`set -e`) сначала собирает и только потом
//!   закрывает приложение: не собралось — работает прежняя версия, ошибка и журнал — в плашке. Скрипт закрывает это приложение и запускает новое,
//!   поэтому ход сборки читается из журнала: метки `##SLVS-STAGE i/n ключ время`, строки
//!   `Compiling …` cargo и итог обёртки `##SLVS-EXIT код время`.
//! * Два обновления сразу не идут: флаг [`Updater`] в процессе (второе нажатие — в панели или в
//!   Telegram — сразу «Обновление уже идёт», без `git fetch`) и `DATA_DIR/update.lock` с pid обёртки.
//! * Запуск из панели и из Telegram — одна функция [`start`]. Само ничего не вливается и не ставится:
//!   в фоне — только проверка (`git fetch`), слияние и установка — по нажатию человека.
//! * Откат: `install-linux.sh` хранит прежнюю сборку (`<AppImage>.prev`, `install.prev.json`),
//!   [`Updater::rollback`] меняет их местами тем же скриптом (`--rollback`).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::git::run_cmd;
use crate::i18n::Lang;
use crate::types::DeskEvent;
use crate::util::{iso_now, Bus};

pub const INSTALL_FILE: &str = "install.json";
const LOCK_FILE: &str = "update.lock";
const RUN_FILE: &str = "update-run.json";
const HISTORY_FILE: &str = "update-history.json";
/// Скрипт установки относительно корня клона.
#[cfg(not(target_os = "macos"))]
pub const SCRIPT: &str = "desk-rs/scripts/install-linux.sh";
#[cfg(target_os = "macos")]
pub const SCRIPT: &str = "desk-rs/scripts/install-macos.sh";
/// Самообновления (сборки из клона) на Windows нет: новая версия ставится новым установщиком.
pub const WINDOWS_MANUAL: &str = "На Windows S.L.V.S. обновляется вручную: скачайте новый установщик и запустите его поверх старой версии (данные в %APPDATA%\\slvs сохранятся)";
pub const WINDOWS_MANUAL_EN: &str = "On Windows S.L.V.S. is updated manually: download the new installer and run it over the old version (data in %APPDATA%\\slvs is kept)";
pub const CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
/// Сколько показывать «Обновлено до …» после перезапуска.
const UPDATED_FRESH_SECS: i64 = 15 * 60;
const MAX_COMMITS: usize = 20;

/// Прежний `install.json` (пишет `install-linux.sh` перед новым): откат возвращает его.
pub const PREV_INSTALL_FILE: &str = "install.prev.json";
const LOG_TAIL: usize = 12;

/// Этапы: ключ, подпись, доля времени по умолчанию (без истории прошлых сборок), секунды по умолчанию.
const STAGES: [(&str, &str, f64); 6] = [
    ("pull", "Получаю изменения", 0.02),
    ("yarn", "Зависимости интерфейса", 0.06),
    ("web", "Сборка интерфейса", 0.07),
    ("cargo", "Сборка Rust", 0.80),
    ("install", "Установка", 0.03),
    ("restart", "Перезапуск…", 0.02),
];
/// Подписи этапов по-английски — в том же порядке, что [`STAGES`].
const STAGES_EN: [&str; 6] = ["Fetching changes", "Interface dependencies", "Building the interface", "Building Rust", "Installing", "Restarting…"];
/// Сборка без истории: ориентир для оценки «осталось».
const DEFAULT_TOTAL_SECS: f64 = 10.0 * 60.0;

/// Обёртка вокруг скрипта: pid — в замок, код выхода — в журнал, замок снимается на выходе.
const WRAPPER: &str = r###"lock="$1"; script="$2"; shift 2
echo "$$" > "$lock"
trap 'rc=$?; echo "##SLVS-EXIT $rc $(date +%s)"; rm -f "$lock"' EXIT
echo "== S.L.V.S.: сборка и установка ($(date '+%F %T'))"
bash "$script" "$@""###;

// ---------- данные ----------

/// `DATA_DIR/install.json` — пишет `install-linux.sh`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstallInfo {
    pub repo: String,
    pub branch: String,
    pub commit: String,
    #[serde(default)]
    pub time: String,
    /// Куда поставлено приложение (AppImage); рядом `<app>.prev` — прежняя сборка для отката.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UpdateCommit {
    pub sha: String,
    pub subject: String,
}

/// Итог проверки.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub available: bool,
    pub current: String,
    pub latest: String,
    pub branch: String,
    pub repo: String,
    /// Новые коммиты, не больше 20, новые сверху.
    pub commits: Vec<UpdateCommit>,
    /// Сколько всего новых коммитов.
    pub count: usize,
    /// HEAD клона.
    pub head: String,
    /// Локальные коммиты клона, которых нет ни в установленной сборке, ни в origin (не больше 20, новые сверху).
    pub local_commits: Vec<UpdateCommit>,
    /// Сколько всего локальных неустановленных коммитов.
    pub local_count: usize,
    /// В клоне незакоммиченные правки отслеживаемых файлов.
    pub dirty: bool,
    /// В клоне есть коммиты, которых нет в `origin/<ветка>`, а origin ушёл вперёд: обновление сливает
    /// их `merge --no-edit`.
    pub diverged: bool,
    /// Насколько HEAD клона отстаёт от `origin/<ветка>`.
    pub behind_local: usize,
    /// Ветка, на которой стоит клон (`None` — отделённый HEAD).
    pub head_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub checked_at: Option<String>,
    /// У клона нет remote `origin` (установка из архива): fetch и сравнение с origin пропускаются,
    /// «Обновить» ставит локальные коммиты клона. Это не ошибка.
    pub no_origin: bool,
    /// Адрес `origin` клона (пусто — нет).
    pub origin_url: String,
    /// Как поставлено приложение: source (клон) или готовая сборка — nsis | scoop | dmg | brew | arch.
    pub kind: String,
    /// Заметки релиза (готовая сборка).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// Страница релиза (готовая сборка).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub release_url: String,
    /// Готовую сборку обновляет менеджер пакетов или root: команда вместо кнопки.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Файл релиза для этой платформы (готовая сборка).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

/// Идущее или последнее неудачное обновление (`DATA_DIR/update-run.json`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RunInfo {
    /// Начало, секунды Unix.
    started: i64,
    from: String,
    to: String,
    log: String,
    /// Скрипт запущен (до этого — `git pull`).
    #[serde(default)]
    spawned: bool,
    /// Ошибка до запуска скрипта (pull, запуск).
    #[serde(default)]
    error: Option<String>,
    /// Pull закончился, секунды Unix.
    #[serde(default)]
    pulled: Option<i64>,
    /// Откат на прежнюю сборку, а не обновление.
    #[serde(default)]
    rollback: bool,
}

/// Прошлые сборки: длительность этапов и число собранных крейтов — для полосы и «осталось».
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct History {
    #[serde(default)]
    pub stages: HashMap<String, f64>,
    #[serde(default)]
    pub crates: usize,
    #[serde(default)]
    pub total: f64,
    #[serde(default)]
    pub updated: Option<Updated>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    pub from: String,
    pub to: String,
    /// Секунды Unix.
    pub at: i64,
    /// Это был откат на прежнюю сборку.
    #[serde(default)]
    pub rollback: bool,
}

/// Прежняя сборка, на которую можно откатиться.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RollbackInfo {
    pub commit: String,
    pub time: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StageInfo {
    pub key: String,
    pub index: usize,
    pub total: usize,
    pub label: String,
}

/// Ответ `GET /api/update`.
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// Есть `install.json` — обновление из клона возможно.
    pub configured: bool,
    #[serde(flatten)]
    pub check: CheckResult,
    pub checking: bool,
    pub can_apply: bool,
    /// Почему кнопка «Обновить» не сработает.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// idle | pulling | building | restarting | failed
    pub state: &'static str,
    pub stage: Option<StageInfo>,
    /// 0–1, не убывает за одно обновление.
    pub progress: f64,
    pub elapsed_sec: Option<u64>,
    pub eta_sec: Option<u64>,
    pub log_tail: Vec<String>,
    pub log_path: Option<String>,
    /// Начало текущего или неудачного обновления (секунды Unix): ключ для «Скрыть».
    pub run_started: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_error: Option<String>,
    /// Недавнее успешное обновление — для «Обновлено до …».
    pub updated: Option<Updated>,
    /// Проект панели с клоном установки (`board/selfproj.rs`): там веб предлагает подключить свой репозиторий.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_project: Option<String>,
    /// Задача обновления поверх своих правок (`merge_task.rs`); заполняет `app/update.rs` по доске.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_task: Option<UpdateTaskView>,
    /// Прежняя сборка для отката (`None` — нечем откатываться).
    pub rollback: Option<RollbackInfo>,
}
mod binary;
mod check;
mod env;
mod merge_task;
mod progress;
mod release;
#[cfg(test)]
mod release_tests;
#[cfg(test)]
pub(crate) mod tests;

pub use check::*;
pub use env::*;
pub use merge_task::*;
pub use progress::*;
pub use release::*;
pub use binary::*;

// ---------- обновлятор ----------

#[derive(Default)]
struct Inner {
    check: Option<CheckResult>,
    checking: bool,
    /// Наибольшая показанная доля для обновления, начатого в `run_started` (полоса не идёт назад).
    max_progress: (i64, f64),
    /// Идёт установка готовой сборки (`binary.rs`).
    bin: Option<BinRun>,
}

pub struct Updater {
    data_dir: PathBuf,
    bus: Bus,
    /// Коммит, из которого собран бинарник (`SLVS_COMMIT` при сборке).
    baked: Option<String>,
    inner: Mutex<Inner>,
    check_lock: tokio::sync::Mutex<()>,
    /// Идёт `apply` (проверка и слияние до запуска скрипта): второй вызов сразу получает отказ.
    applying: AtomicBool,
    /// Версия этой сборки ([`crate::VERSION`]; в тестах — своя).
    pub(crate) version: String,
    http: reqwest::Client,
    /// Адрес GitHub API ([`GITHUB_API`]; в тестах — заглушка).
    pub(crate) api_base: String,
    /// Зеркало с релизами ([`PUBLIC_REPO`]; `None` — готовая сборка релизы не проверяет).
    pub(crate) repo: Option<String>,
    /// Подменённое описание установки (тесты); `None` — [`Probe::current`].
    pub(crate) probe: Mutex<Option<Probe>>,
    /// Язык текстов статуса и ошибок (`DeskConfig::lang`; меняется на лету по `LangChanged`).
    lang: Mutex<Lang>,
}

/// Сбрасывает [`Updater::applying`], чем бы ни кончился `apply`.
struct Applying<'a>(&'a AtomicBool);

impl Drop for Applying<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Ответ на повторный запуск.
pub const ALREADY: &str = "Обновление уже идёт";
pub const ALREADY_EN: &str = "An update is already in progress";

/// [`ALREADY`] на языке панели.
pub fn already(lang: Lang) -> &'static str {
    lang.tr(ALREADY, ALREADY_EN)
}

/// Ошибка — «обновление уже идёт» (на любом языке).
pub fn is_already(e: &str) -> bool {
    e == ALREADY || e == ALREADY_EN
}

/// Коммит сборки, если `build.rs` его знал.
pub fn baked_commit() -> Option<String> {
    option_env!("SLVS_COMMIT").map(str::to_string).filter(|s| s.len() >= 7)
}

pub fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Updater {
    pub fn new(data_dir: PathBuf, bus: Bus, baked: Option<String>) -> Arc<Updater> {
        let repo = PUBLIC_REPO.map(str::to_string);
        Self::with(data_dir, bus, baked, crate::VERSION.to_string(), GITHUB_API.to_string(), repo, None)
    }

    pub(crate) fn with(data_dir: PathBuf, bus: Bus, baked: Option<String>, version: String, api_base: String, repo: Option<String>, probe: Option<Probe>) -> Arc<Updater> {
        Arc::new(Updater {
            data_dir,
            bus,
            baked,
            inner: Mutex::new(Inner::default()),
            check_lock: tokio::sync::Mutex::new(()),
            applying: AtomicBool::new(false),
            version,
            http: http_client(),
            api_base,
            repo,
            probe: Mutex::new(probe),
            lang: Mutex::new(Lang::default()),
        })
    }

    /// Язык текстов для панели.
    pub fn lang(&self) -> Lang {
        *self.lang.lock().unwrap()
    }

    pub fn set_lang(&self, lang: Lang) {
        *self.lang.lock().unwrap() = lang;
    }

    pub fn install_info(&self) -> Option<InstallInfo> {
        let text = std::fs::read_to_string(self.data_dir.join(INSTALL_FILE)).ok()?;
        serde_json::from_str::<InstallInfo>(&text).ok().filter(|i| !i.repo.is_empty() && !i.branch.is_empty())
    }

    fn lock_path(&self) -> PathBuf {
        self.data_dir.join(LOCK_FILE)
    }

    fn read_json<T: serde::de::DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_str(&std::fs::read_to_string(self.data_dir.join(name)).ok()?).ok()
    }

    fn write_json<T: Serialize>(&self, name: &str, value: &T) {
        let _ = std::fs::create_dir_all(&self.data_dir);
        let _ = std::fs::write(self.data_dir.join(name), serde_json::to_string_pretty(value).unwrap_or_default());
    }

    fn history(&self) -> History {
        self.read_json(HISTORY_FILE).unwrap_or_default()
    }

    /// pid, держащий замок, если он жив.
    fn lock_holder(&self) -> Option<i32> {
        let text = std::fs::read_to_string(self.lock_path()).ok()?;
        let pid: i32 = text.split_whitespace().next()?.parse().ok()?;
        pid_alive(pid).then_some(pid)
    }

    /// Берёт замок (сначала на этот процесс; обёртка потом пишет туда свой pid).
    fn acquire_lock(&self) -> Result<(), String> {
        let path = self.lock_path();
        if path.exists() {
            if self.lock_holder().is_some() {
                return Err(already(self.lang()).into());
            }
            let _ = std::fs::remove_file(&path);
        }
        let _ = std::fs::create_dir_all(&self.data_dir);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_| already(self.lang()).to_string())?;
        let _ = write!(f, "{}", std::process::id());
        Ok(())
    }

    fn release_lock(&self) {
        let _ = std::fs::remove_file(self.lock_path());
    }

    /// Установленный коммит: из бинарника, если клон его знает, иначе из `install.json`.
    async fn current_commit(&self, info: &InstallInfo) -> String {
        if let Some(b) = &self.baked {
            if b != &info.commit && git(Path::new(&info.repo), &["cat-file", "-e", &format!("{b}^{{commit}}")], SHORT).await.is_ok() {
                return b.clone();
            }
        }
        info.commit.clone()
    }

    /// Проверка обновлений: клон (`install.json`) или релиз зеркала для готовой сборки (по запросу —
    /// сразу, не дожидаясь часа). Установка, которая не обновляется из программы, — `None`.
    pub async fn check(&self) -> Option<CheckResult> {
        let Some(info) = self.install_info() else {
            let kind = self.install_kind();
            return match self.tracks_releases(kind) {
                true => Some(self.check_release(kind, true).await),
                false => None,
            };
        };
        let _guard = self.check_lock.lock().await;
        self.inner.lock().unwrap().checking = true;
        let current = self.current_commit(&info).await;
        let mut result = check_repo(Path::new(&info.repo), &info.branch, &current, self.lang()).await;
        result.kind = InstallKind::Source.key().to_string();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.checking = false;
            inner.check = Some(result.clone());
        }
        Some(result)
    }

    /// Почему нельзя обновиться кнопкой. Отсутствие `origin` не помеха: без него ставятся локальные
    /// коммиты клона (слитые задачи доски), а свой репозиторий человек подключает в настройках.
    fn blocked(&self, info: &InstallInfo, c: &CheckResult) -> Option<String> {
        let lang = self.lang();
        if !Path::new(&info.repo).join(SCRIPT).is_file() {
            return Some(no_script(lang));
        }
        if c.dirty {
            return Some(match lang {
                Lang::Ru => format!("В клоне {} есть незакоммиченные правки — уберите их (git stash) или обновите вручную", info.repo),
                Lang::En => format!("The clone {} has uncommitted changes — remove them (git stash) or update manually", info.repo),
            });
        }
        if let Some(h) = &c.head_branch {
            if h != &info.branch {
                return Some(match lang {
                    Lang::Ru => format!("В клоне выбрана ветка {h}, а не {}", info.branch),
                    Lang::En => format!("The clone is on branch {h}, not {}", info.branch),
                });
            }
        } else if !c.latest.is_empty() {
            return Some(lang.tr("В клоне отделённый HEAD — переключитесь на ветку", "The clone has a detached HEAD — switch to a branch").into());
        }
        None
    }

    /// Состояние для интерфейса; заодно подводит итог закончившегося обновления.
    pub async fn status(&self) -> UpdateStatus {
        let Some(info) = self.install_info() else {
            return self.binary_status(self.install_kind());
        };
        let mut s = UpdateStatus { configured: true, state: "idle", ..Default::default() };
        {
            let inner = self.inner.lock().unwrap();
            s.checking = inner.checking;
            s.check = inner.check.clone().unwrap_or_else(|| CheckResult {
                current: info.commit.clone(),
                branch: info.branch.clone(),
                repo: info.repo.clone(),
                kind: InstallKind::Source.key().to_string(),
                ..Default::default()
            });
        }
        s.blocked = self.blocked(&info, &s.check);
        s.can_apply = s.check.available && s.blocked.is_none() && s.check.error.is_none();
        self.fill_run(&info, &mut s);
        if s.state != "idle" {
            s.can_apply = s.state == "failed" && s.can_apply;
        }
        let history = self.history();
        s.updated = history.updated.filter(|u| now_secs() - u.at < UPDATED_FRESH_SECS);
        s.rollback = self.rollback_info(&info);
        s
    }

    /// Прежняя сборка: `install.prev.json` и `<app>.prev` рядом с приложением (только Linux).
    pub fn rollback_info(&self, info: &InstallInfo) -> Option<RollbackInfo> {
        if !cfg!(target_os = "linux") || info.app.is_empty() || !Path::new(&format!("{}.prev", info.app)).is_file() {
            return None;
        }
        let prev: InstallInfo = self.read_json(PREV_INSTALL_FILE)?;
        (!prev.commit.is_empty()).then_some(RollbackInfo { commit: prev.commit, time: prev.time })
    }

    /// Подключение своего репозитория к клону установки: `git remote add origin <url>` (или
    /// `set-url`, если `origin` уже есть) и `git push -u origin <ветка>` без force. Ошибка push
    /// возвращается человеку текстом, `origin` при этом остаётся — адрес можно поправить и повторить.
    /// После успеха проверка идёт уже по `origin/<ветка>`.
    pub async fn connect_origin(&self, url: &str) -> Result<String, String> {
        let lang = self.lang();
        let info = self.install_info().ok_or_else(|| no_install(lang))?;
        let repo = Path::new(&info.repo);
        if !repo.join(".git").exists() {
            return Err(match lang {
                Lang::Ru => format!("Нет клона из install.json: {}", info.repo),
                Lang::En => format!("The clone from install.json is missing: {}", info.repo),
            });
        }
        let url = url.trim();
        if url.is_empty() {
            return Err(lang
                .tr(
                    "Пустой адрес репозитория: вставьте ссылку на свой репозиторий (GitHub, GitLab, ssh или https)",
                    "Empty repository address: paste a link to your repository (GitHub, GitLab, ssh or https)",
                )
                .into());
        }
        let branch = if info.branch.trim().is_empty() {
            let head = git(repo, &["symbolic-ref", "--short", "-q", "HEAD"], SHORT).await.ok().filter(|s| !s.is_empty());
            head.unwrap_or_else(|| "main".into())
        } else {
            info.branch.clone()
        };
        match git(repo, &["remote", "get-url", "origin"], SHORT).await {
            Ok(old) if !old.trim().is_empty() => {
                if old.trim() != url {
                    git(repo, &["remote", "set-url", "origin", url], SHORT).await.map_err(|e| match lang {
                        Lang::Ru => format!("Не поменять адрес origin: {e:#}"),
                        Lang::En => format!("Could not change the origin address: {e:#}"),
                    })?;
                }
            }
            _ => {
                git(repo, &["remote", "add", "origin", url], SHORT).await.map_err(|e| match lang {
                    Lang::Ru => format!("Не добавить origin: {e:#}"),
                    Lang::En => format!("Could not add origin: {e:#}"),
                })?;
            }
        }
        if let Err(e) = git(repo, &["push", "-u", "origin", &format!("HEAD:refs/heads/{branch}")], Duration::from_secs(180)).await {
            // origin оставляем: человек поправит адрес или доступ и нажмёт «Подключить» ещё раз.
            let why = push_hint(&format!("{e:#}"), lang);
            let out = first_lines(&format!("{e:#}"), 6);
            return Err(match lang {
                Lang::Ru => format!("Репозиторий {url} подключён, но отправить исходники не удалось.\n{why}\nВывод git:\n{out}"),
                Lang::En => format!("Repository {url} is connected, but the sources could not be pushed.\n{why}\ngit output:\n{out}"),
            });
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.check = None;
        }
        self.check().await;
        Ok(match lang {
            Lang::Ru => format!("Исходники отправлены в {url} ({branch}), origin подключён"),
            Lang::En => format!("Sources pushed to {url} ({branch}), origin connected"),
        })
    }

    fn crate_total(&self, info: &InstallInfo, history: &History) -> usize {
        if history.crates > 0 {
            return history.crates;
        }
        // Первая сборка: пакетов в Cargo.lock — верхняя граница числа `Compiling`.
        std::fs::read_to_string(Path::new(&info.repo).join("desk-rs/Cargo.lock"))
            .map(|t| t.matches("[[package]]").count())
            .unwrap_or(0)
    }

    fn fill_run(&self, info: &InstallInfo, s: &mut UpdateStatus) {
        let Some(run) = self.read_json::<RunInfo>(RUN_FILE) else { return };
        let log_text = std::fs::read_to_string(&run.log).unwrap_or_default();
        let log = parse_log(&log_text);
        let holder = self.lock_holder();
        let now = now_secs();
        s.run_started = Some(run.started);
        s.log_path = Some(run.log.clone());
        s.log_tail = tail_lines(&log_text, LOG_TAIL);
        s.elapsed_sec = Some((now - run.started).max(0) as u64);
        let history = self.history();
        let lang = self.lang();
        if let Some(err) = &run.error {
            s.state = "failed";
            s.run_error = Some(err.clone());
            return;
        }
        let running = holder.is_some();
        if !running {
            match log.exit {
                Some((0, _)) if run.spawned => {
                    self.finish_success(&run, &log, &history);
                    return;
                }
                Some((code, _)) => {
                    s.state = "failed";
                    s.run_error = Some(match lang {
                        Lang::Ru => format!("Сборка завершилась с кодом {code}"),
                        Lang::En => format!("The build exited with code {code}"),
                    });
                    return;
                }
                None => {
                    s.state = "failed";
                    s.run_error = Some(if run.spawned {
                        lang.tr("Сборка прервалась", "The build was interrupted").into()
                    } else {
                        lang.tr("Обновление прервалось", "The update was interrupted").into()
                    });
                    return;
                }
            }
        }
        let pulling = !run.spawned;
        let (progress, stage, eta) = estimate(&log, pulling, run.started, now, &history, self.crate_total(info, &history), lang);
        s.state = if pulling {
            "pulling"
        } else if stage.key == "restart" {
            "restarting"
        } else {
            "building"
        };
        let mut inner = self.inner.lock().unwrap();
        if inner.max_progress.0 != run.started {
            inner.max_progress = (run.started, 0.0);
        }
        inner.max_progress.1 = inner.max_progress.1.max(progress);
        s.progress = inner.max_progress.1;
        s.eta_sec = eta;
        s.stage = Some(stage);
    }

    fn finish_success(&self, run: &RunInfo, log: &LogProgress, old: &History) {
        let stages = stage_durations(log, run.started, run.pulled);
        let total = log.exit.map(|e| (e.1 - run.started).max(0) as f64).unwrap_or(old.total);
        let complete = STAGES.iter().all(|st| stages.contains_key(st.0));
        let history = History {
            stages: if complete { stages } else { old.stages.clone() },
            crates: if log.compiled > 0 { log.compiled } else { old.crates },
            total,
            updated: Some(Updated { from: run.from.clone(), to: run.to.clone(), at: now_secs(), rollback: run.rollback }),
        };
        self.write_json(HISTORY_FILE, &history);
        let _ = std::fs::remove_file(self.data_dir.join(RUN_FILE));
        // Прежний итог проверки устарел: install.json уже про новый коммит.
        self.inner.lock().unwrap().check = None;
    }

    /// Запуск обновления. Свои коммиты и новое в origin — [`Applied::Task`]: клон не трогается,
    /// задачу заводит [`start`]. Иначе fast-forward (после `fetch` проверки) сразу, сборка — в фоне.
    pub async fn apply(self: &Arc<Self>) -> Result<Applied, String> {
        let lang = self.lang();
        if cfg!(windows) {
            return Err(lang.tr(WINDOWS_MANUAL, WINDOWS_MANUAL_EN).into());
        }
        let info = self.install_info().ok_or_else(|| no_install(lang))?;
        if self.applying.swap(true, Ordering::SeqCst) {
            return Err(already(lang).into());
        }
        let _applying = Applying(&self.applying);
        if self.lock_holder().is_some() {
            return Err(already(lang).into());
        }
        let check = self.check().await.ok_or(lang.tr("Нет install.json", "No install.json"))?;
        if let Some(e) = &check.error {
            return Err(check_failed(e, lang));
        }
        if !check.available {
            return Err(up_to_date(lang).into());
        }
        if let Some(b) = self.blocked(&info, &check) {
            return Err(b);
        }
        if check.diverged {
            let preview = preview_merge(Path::new(&info.repo), &info.branch).await;
            return Ok(Applied::Task(UpdatePlan {
                branch: info.branch.clone(),
                repo: info.repo.clone(),
                target: check.latest.clone(),
                current: check.current.clone(),
                commits: check.commits.clone(),
                count: check.count,
                local_commits: check.local_commits.clone(),
                local_count: check.local_count,
                preview,
            }));
        }
        self.acquire_lock()?;
        // Влитая задача обновления дошла до сборки — её запись больше не нужна.
        self.set_update_task(None);
        let logs = self.data_dir.join("logs");
        let _ = std::fs::create_dir_all(&logs);
        let log = logs.join(format!("update-{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let run = RunInfo {
            started: now_secs(),
            from: check.current.clone(),
            to: check.latest.clone(),
            log: log.to_string_lossy().into_owned(),
            ..Default::default()
        };
        self.write_json(RUN_FILE, &run);
        self.bus.emit(DeskEvent::UpdateChanged { manual: false });
        let mut run = run;
        match sync_with_origin(Path::new(&info.repo), &info.branch, &check, &log).await {
            Ok(head) => {
                run.to = head;
                self.write_json(RUN_FILE, &run);
            }
            Err(e) => {
                self.fail_run(run, e.clone());
                return Err(e);
            }
        }
        let me = self.clone();
        tokio::spawn(async move {
            if let Err(e) = me.spawn_script(&info, run.clone(), &[]).await {
                me.fail_run(run, e);
            }
            me.bus.emit(DeskEvent::UpdateChanged { manual: false });
        });
        Ok(Applied::Build)
    }

    /// Откат на прежнюю сборку: `install-linux.sh --rollback` (в отдельной сессии, как обновление)
    /// меняет местами `<app>` и `<app>.prev`, `install.json` и `install.prev.json`, перезапускает панель.
    pub async fn rollback(self: &Arc<Self>) -> Result<(), String> {
        let lang = self.lang();
        let info = self.install_info().ok_or(lang.tr("Нет install.json: откатываться не от чего", "No install.json: nothing to roll back from"))?;
        let prev = self.rollback_info(&info).ok_or(lang.tr(
            "Прежней сборки нет: откат возможен после обновления, поставленного этой версией скрипта (только Linux)",
            "No previous build: rollback is possible after an update installed by this version of the script (Linux only)",
        ))?;
        if !Path::new(&info.repo).join(SCRIPT).is_file() {
            return Err(no_script(lang));
        }
        if self.applying.swap(true, Ordering::SeqCst) {
            return Err(already(lang).into());
        }
        let _applying = Applying(&self.applying);
        self.acquire_lock()?;
        let logs = self.data_dir.join("logs");
        let _ = std::fs::create_dir_all(&logs);
        let log = logs.join(format!("rollback-{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let current = self.current_commit(&info).await;
        let run = RunInfo { started: now_secs(), from: current, to: prev.commit, log: log.to_string_lossy().into_owned(), rollback: true, ..Default::default() };
        append(&log, &format!("##SLVS-STAGE 1/6 pull {}\n== Откат на прежнюю сборку {}\n", run.started, &run.to[..run.to.len().min(10)]));
        self.write_json(RUN_FILE, &run);
        self.bus.emit(DeskEvent::UpdateChanged { manual: false });
        if let Err(e) = self.spawn_script(&info, run.clone(), &["--rollback"]).await {
            self.fail_run(run, e.clone());
            return Err(e);
        }
        Ok(())
    }

    /// Обновление не дошло до сборки: ошибка — в журнал и `update-run.json`, замок снят.
    fn fail_run(&self, run: RunInfo, e: String) {
        append(Path::new(&run.log), &format!("Ошибка: {e}\n"));
        self.write_json(RUN_FILE, &RunInfo { error: Some(e), ..run });
        self.release_lock();
        self.bus.emit(DeskEvent::UpdateChanged { manual: false });
    }

    async fn spawn_script(&self, info: &InstallInfo, mut run: RunInfo, args: &[&str]) -> Result<(), String> {
        let repo = Path::new(&info.repo);
        let log = PathBuf::from(&run.log);
        let env = build_env(std::env::vars(), None, &dirs::home_dir().unwrap_or_default());
        let login = login_shell_env(&env).await;
        let login_path = login.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone());
        let env = with_login_vars(build_env(std::env::vars(), login_path.as_deref(), &dirs::home_dir().unwrap_or_default()), &login);
        run.pulled = Some(now_secs());
        // Отметка до запуска: быстрый скрипт может закончиться раньше, чем мы её запишем.
        run.spawned = true;
        self.write_json(RUN_FILE, &run);
        spawn_detached(&repo.join(SCRIPT), args, repo, &self.lock_path(), &log, &env).map_err(|e| match self.lang() {
            Lang::Ru => format!("Не запустить сборку: {e}"),
            Lang::En => format!("Could not start the build: {e}"),
        })
    }
}

/// Что сделало «Обновить».
#[derive(Debug, Clone, PartialEq)]
pub enum Started {
    /// Идёт сборка и установка (готовая сборка — скачивание и установка релиза).
    Build,
    /// Заведена задача обновления (свои правки + новое в origin).
    Task { project: String, id: String, number: u64 },
}

/// Запуск обновления из панели, Telegram или куратором: [`Updater::apply`]; свои правки и новое в
/// origin — задача обновления в проекте с клоном установки (`board/selfproj.rs`). Пока она не
/// закрыта, второй не заводится.
pub async fn start(desk: &Arc<crate::Desk>) -> Result<Started, String> {
    if desk.updater.install_info().is_none() {
        // Готовая сборка: скачать и поставить релиз зеркала; перед закрытием — снимок для продолжения.
        let d = desk.clone();
        desk.updater.apply_binary(Box::new(move || crate::resume::on_shutdown(&d, "update"))).await?;
        return Ok(Started::Build);
    }
    if let Some(v) = crate::board::selfproj::update_task_view(desk).await.filter(|v| matches!(v.state, "running" | "blocked")) {
        return Err(match desk.config().lang {
            Lang::Ru => format!("Уже идёт задача обновления #{} «{}»", v.number, v.title),
            Lang::En => format!("Update task #{} \"{}\" is already running", v.number, v.title),
        });
    }
    match desk.updater.apply().await? {
        Applied::Build => Ok(Started::Build),
        Applied::Task(plan) => crate::board::selfproj::create_update_task(desk, &plan).await,
    }
}

/// Влить origin в клон: ничего нового — ничего; иначе fast-forward (не rebase и не reset).
/// Разошедшиеся ветки сюда не попадают — для них задача обновления. Возвращает HEAD для сборки.
pub async fn sync_with_origin(repo: &Path, branch: &str, check: &CheckResult, log: &Path) -> Result<String, String> {
    let started = now_secs();
    let remote = format!("refs/remotes/origin/{branch}");
    if check.behind_local == 0 {
        append(log, &format!("##SLVS-STAGE 1/6 pull {started}\n== origin/{branch} уже в клоне — собираю локальный HEAD\n"));
    } else {
        append(log, &format!("##SLVS-STAGE 1/6 pull {started}\n== git merge --ff-only origin/{branch}\n"));
        match git(repo, &["merge", "--ff-only", &remote], Duration::from_secs(120)).await {
            Ok(out) => append(log, &format!("{out}\n")),
            Err(e) => return Err(format!("git merge --ff-only: {e:#}")),
        }
    }
    git(repo, &["rev-parse", "HEAD"], SHORT).await.map_err(|e| format!("git rev-parse: {e:#}"))
}

/// Нет `install.json` — ответ панели.
fn no_install(lang: Lang) -> String {
    lang.tr("Нет install.json: поставьте S.L.V.S. скриптом install-linux.sh", "No install.json: install S.L.V.S. with the install-linux.sh script").into()
}

fn no_script(lang: Lang) -> String {
    match lang {
        Lang::Ru => format!("В клоне нет {SCRIPT}"),
        Lang::En => format!("The clone has no {SCRIPT}"),
    }
}

pub(super) fn check_failed(e: &str, lang: Lang) -> String {
    match lang {
        Lang::Ru => format!("Проверка не удалась: {e}"),
        Lang::En => format!("Check failed: {e}"),
    }
}

pub(super) fn up_to_date(lang: Lang) -> &'static str {
    lang.tr("Уже установлена последняя версия", "The latest version is already installed")
}

fn append(path: &Path, text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Понятная причина, почему `git push` в свой репозиторий не прошёл.
fn push_hint(e: &str, lang: Lang) -> &'static str {
    let low = e.to_lowercase();
    if low.contains("authentication failed")
        || low.contains("could not read username")
        || low.contains("could not read password")
        || low.contains("permission denied")
        || low.contains("terminal prompts disabled")
        || low.contains("access denied")
    {
        lang.tr(
            "Нет доступа к репозиторию: войдите в git на этой машине (`gh auth login` или `glab auth login`) либо настройте ssh-ключ.",
            "No access to the repository: sign in to git on this machine (`gh auth login` or `glab auth login`) or set up an ssh key.",
        )
    } else if low.contains("non-fast-forward") || low.contains("rejected") || low.contains("fetch first") || low.contains("[remote rejected]") {
        lang.tr(
            "В репозитории уже есть другие коммиты. Подключите пустой репозиторий (без README и лицензии) или пришлите эти коммиты вручную.",
            "The repository already has other commits. Connect an empty repository (without README and license) or push these commits manually.",
        )
    } else if low.contains("not found") || low.contains("does not appear to be a git repository") || low.contains("repository not found") {
        lang.tr("Репозиторий не найден: проверьте адрес и имя владельца.", "Repository not found: check the address and the owner name.")
    } else {
        lang.tr("Проверьте адрес, доступ к репозиторию и что он пустой.", "Check the address, access to the repository and that it is empty.")
    }
}

/// Первые `n` строк вывода команды — для сообщения человеку.
fn first_lines(text: &str, n: usize) -> String {
    text.lines().filter(|l| !l.trim().is_empty()).take(n).collect::<Vec<_>>().join("\n")
}

/// `setsid -f bash -c WRAPPER`: своя сессия, без терминала и stdin, вывод — в журнал. Процесс
/// переживает закрытие приложения (его закрывает сам скрипт) и не остаётся у нас зомби.
#[cfg(target_os = "macos")]
pub fn spawn_detached(script: &Path, args: &[&str], cwd: &Path, lock: &Path, log: &Path, env: &[(String, String)]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    // На macOS нет программы setsid: та же своя сессия — через setsid(2) в ребёнке; ждём его в
    // отдельной нити, чтобы не оставался зомби, если сборка упала и приложение живёт дальше.
    extern "C" {
        fn setsid() -> i32;
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let mut cmd = desk_claude::command::std_command("bash");
    cmd.args(["-c", WRAPPER, "slvs-update"])
        .arg(lock)
        .arg(script)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    // SAFETY: в pre_exec — только setsid(2), он async-signal-safe.
    unsafe {
        cmd.pre_exec(|| if setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn spawn_detached(script: &Path, args: &[&str], cwd: &Path, lock: &Path, log: &Path, env: &[(String, String)]) -> std::io::Result<()> {
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
    let status = desk_claude::command::std_command("setsid")
        .arg("-f")
        .args(["bash", "-c", WRAPPER, "slvs-update"])
        .arg(lock)
        .arg(script)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(format!("setsid: {status}")));
    }
    Ok(())
}

/// Проверка при старте и раз в 30 минут (релизы зеркала для готовой сборки — не чаще раза в час,
/// [`RELEASE_EVERY_SECS`]); изменения — событием во фронт. Только проверка: ставит человек.
pub async fn check_loop(updater: Arc<Updater>) {
    // Язык панели сменили в настройках — тексты статуса и ошибок дальше на новом.
    let mut rx = updater.bus.subscribe();
    let me = updater.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(DeskEvent::LangChanged { lang }) => me.set_lang(lang),
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    tokio::time::sleep(Duration::from_secs(5)).await;
    loop {
        let before = updater.inner.lock().unwrap().check.as_ref().map(|c| (c.latest.clone(), c.error.is_some()));
        let after = if updater.install_info().is_some() {
            updater.check().await
        } else {
            let kind = updater.install_kind();
            match updater.tracks_releases(kind) {
                true => Some(updater.check_release(kind, false).await),
                false => None,
            }
        };
        if after.map(|c| (c.latest, c.error.is_some())) != before {
            updater.bus.emit(DeskEvent::UpdateChanged { manual: false });
        }
        tokio::time::sleep(CHECK_EVERY).await;
    }
}

