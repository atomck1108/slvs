//! Хранение своей доски: `DATA_DIR/boards/<проект>.json`, запись атомарная (файл рядом и rename).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Запись в истории задачи.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub at: String,
    /// `create`, `move`, `phase`, `send`, `peer`, `report`, `ask`, `merge`, `error`, `owner`…
    pub kind: String,
    pub text: String,
}

/// Задача своей доски.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    /// Видимый номер задачи в проекте (`#12`): по порядку заведения, не меняется и не
    /// переиспользуется. 0 — ещё не выдан (старый файл доски): выдаётся при загрузке.
    pub number: u64,
    pub title: String,
    pub description: String,
    /// Абсолютные пути файлов задачи (в `uploads/<проект>/board/<id>/`).
    pub attachments: Vec<String>,
    pub status: String,
    /// id задач, которые должны быть в Done до старта.
    pub deps: Vec<String>,
    /// Папка git-репозитория задачи (у проекта с несколькими репозиториями — свой на задачу).
    pub repo: Option<String>,
    /// Имя репозитория для карточки (папка).
    pub repo_name: Option<String>,
    /// Ветка, от которой задача ответвилась и куда вливается.
    pub base_branch: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    /// Сессия панели (id), сессия CLI для `--resume`.
    pub session_id: Option<String>,
    pub sdk_session_id: Option<String>,
    /// С какой модели агент запущен последний раз (`""` — по умолчанию).
    pub launched_model: Option<String>,
    /// Агент на запасной модели (`failover.rs`): с неё он и перезапускается, пока своя недоступна.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failover_model: Option<String>,
    /// Почему переключён: «Claude недоступен (лимит 95 % до 17:40)».
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failover_reason: Option<String>,
    /// Пауза: своя модель недоступна, а модели не слабее нет (`failover::strong_enough`) — причина.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failover_pause: Option<String>,
    /// Модель, на которой последний раз шёл разговор CLI (`sdk_session_id`): запуск на модели
    /// другого провайдера (маршрут `claude`/`cursor`/`bothub`/`other`) — новый разговор с
    /// передачей дел, а не `--resume` прежнего (`session.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_model: Option<String>,
    /// `queued` (ждёт зависимостей или места), `working`, `ready` (ход фазы закончен), `blocked`
    /// (ждёт разрешения или ответа), `exited` (сессия закрыта или упала), `idle`.
    pub phase_status: Option<String>,
    pub phase_at: Option<String>,
    /// Фаза, которую нужно начать, когда освободится место или выполнятся зависимости.
    pub pending_phase: Option<String>,
    /// Сообщения агенту, пока задача ждала в очереди: уходят вместе с сообщением фазы при её
    /// штатном запуске (сообщение не поднимает сессию в обход `maxParallel`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub held_messages: Vec<String>,
    pub blocked_reason: Option<String>,
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
    pub redmine: Option<i64>,
    /// Последний итог агента (текст последнего ответа фазы), обрезанный.
    pub last_report: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub history: Vec<HistoryEntry>,
    /// Задача пришла из agtx: только для чтения, пока агент agtx её не закончит.
    pub agtx: Option<AgtxOrigin>,
    /// Номер задачи в agtx, если пришла оттуда (вторичная отметка; задача уже своя).
    pub agtx_ref: Option<String>,
    /// Автопуть: сколько раз ревью вернуло задачу в работу и сколько раз слияние отдавалось
    /// агенту (конфликт, незакоммиченное).
    pub review_rounds: u32,
    pub merge_attempts: u32,
    /// Кто завёл: `owner`, `curator`, `redmine`, `agtx`.
    pub source: String,
    /// Важность: очередь запускает сначала срочные.
    pub priority: Priority,
    /// Ручной порядок внутри уровня важности (меньше — раньше; равные — по возрасту).
    pub order: i64,
    /// Заморожена владельцем или куратором: очередь её не запускает, на доске — внизу колонки.
    pub frozen: bool,
    /// Делает куратор сам (`take_task`): заморожена, агента нет; снимается разморозкой и в Done.
    pub curator: bool,
    /// Критерии готовности («готово, когда…»): из `create_task`, правит владелец (`quality/`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub acceptance: String,
    /// MCP задачи (`mcp_pick.rs`): имена серверов, `auto` или `all`; пусто — `auto`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp: Vec<String>,
    /// Набор MCP, с которым запущена сессия: при `--resume` тот же (кэш промпта не ломается).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_set: Option<Vec<String>>,
    /// Серверы, которые куратор дал по `request_mcp`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp_granted: Vec<String>,
    /// Сколько раз подряд ревью или проверки вернули задачу в работу (`quality/`).
    pub returns: u32,
    /// Модель, на которую задачу перезапустили после возвратов (`quality/`, `retryOtherModelAfter`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_model: Option<String>,
    /// Последний прогон ворот качества перед слиянием: синхронизация с базой, проверки, ревью.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<super::quality::QualityRun>,
    /// Бюджет задачи, $ (`budget.rs`); `None` — без бюджета.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
    /// Размер S/M/L: оценка агента на Planning или владельца/куратора.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_track: Option<super::budget::Track>,
    /// Поля задачи сборки владельца ([`crate::ext::TaskExt`]).
    #[serde(flatten)]
    pub ext: crate::ext::TaskExt,
    /// Ворота идут сейчас (этап, попытка, группы процессов проверок): переживают перезапуск панели (`gate_resume.rs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<super::gate_resume::GateState>,
    /// Планирование очереди: размер, пути задачи, предпланирование, причина ожидания (`schedule.rs`).
    #[serde(skip_serializing_if = "super::schedule::TaskSched::is_empty")]
    pub sched: super::schedule::TaskSched,
    /// Защищённые файлы, правки которых владелец разрешил слить (`protected.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected_ok: Vec<String>,
    /// Уровень рассуждения задачи (`low`…`max`) от куратора или владельца; `None` — `board.effort`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// С каким уровнем запущена сессия и как он лёг на модель (`models::effort`): смена уровня —
    /// перезапуск с `--resume` на границе фазы.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launched_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_note: Option<String>,
}

/// Уровень важности задачи (`urgent`, `high`, `normal`, `low`); неизвестное значение — обычный.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", from = "String")]
pub enum Priority {
    Urgent,
    High,
    #[default]
    Normal,
    Low,
}

impl From<String> for Priority {
    fn from(s: String) -> Priority {
        Priority::parse(&s).unwrap_or_default()
    }
}

impl Priority {
    pub const ALL: [Priority; 4] = [Priority::Urgent, Priority::High, Priority::Normal, Priority::Low];

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Urgent => "urgent",
            Priority::High => "high",
            Priority::Normal => "normal",
            Priority::Low => "low",
        }
    }

    /// Разбор от куратора и из HTTP: английские имена или русские слова.
    pub fn parse(s: &str) -> Option<Priority> {
        match s.trim().to_lowercase().as_str() {
            "urgent" | "срочно" | "срочная" | "срочный" | "critical" => Some(Priority::Urgent),
            "high" | "высокий" | "высокая" | "важно" => Some(Priority::High),
            "normal" | "обычный" | "обычная" | "medium" | "" => Some(Priority::Normal),
            "low" | "низкий" | "низкая" => Some(Priority::Low),
            _ => None,
        }
    }
}

/// Настройки отображения доски проекта: одни на ПК и телефоне.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BoardSettings {
    /// Колонки, скрытые вручную (`backlog`, `planning`, `running`, `review`, `done`, `active`).
    pub hidden_columns: Vec<String>,
    /// Прятать пустые Planning и Review.
    pub auto_hide_empty: bool,
    /// Planning, Running и Review — одна колонка «В работе» с отметкой этапа на карточке.
    pub merge_phases: bool,
    /// Компактные карточки (одна строка заголовка, две строки описания, строка сведений).
    pub compact: bool,
}

impl Default for BoardSettings {
    fn default() -> Self {
        BoardSettings { hidden_columns: vec![], auto_hide_empty: true, merge_phases: false, compact: true }
    }
}

/// Ключи колонок, которые можно скрыть.
pub const COLUMN_KEYS: [&str; 6] = ["backlog", "planning", "running", "review", "done", "active"];

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgtxOrigin {
    pub project_id: String,
    pub task_id: String,
}

/// Разрешение на разговор двух задач: `b` — id или `*`; `message` включает чтение.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub a: String,
    pub b: String,
    pub mode: String,
}

/// Куратор проекта: одна постоянная сессия.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Curator {
    pub session_id: Option<String>,
    pub sdk_session_id: Option<String>,
    pub model: Option<String>,
    /// Заметки, которые не будили куратора (`board.wakeCurator: false`): отдаются `get_notifications`.
    pub inbox: Vec<HistoryEntry>,
    /// Прежние разговоры куратора (после «Очистить историю» или «Сделать куратором» другого чата):
    /// обычные старые чаты, куратором сами больше не подхватываются.
    pub retired: Vec<String>,
    /// Уровень рассуждения следующего хода (`next_effort`); `None` — `board.effort`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Уровень держится и после хода (иначе — один ход).
    pub effort_sticky: bool,
    /// Сессия CLI, в которой уровень `effort` уже действует: её конец хода снимает разовый уровень.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_session: Option<String>,
    /// Свой уровень, с которым запущен процесс куратора (`None` — доски).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launched_effort: Option<String>,
    /// Модель до подмены на вариант с уровнем (`gpt-…-low`): к ней куратор возвращается без своего уровня.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort_model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BoardFile {
    pub tasks: Vec<Task>,
    pub grants: Vec<Grant>,
    pub curator: Curator,
    /// Импорт из agtx уже был.
    pub imported_agtx: bool,
    /// Старые задачи проекта (баги `bugsFile`, заметки `notesDir`) уже перенесены (`migrate::import_legacy`).
    pub imported_legacy: bool,
    /// Последний выданный номер задачи (удалённые номера не переиспользуются).
    pub last_number: u64,
    pub settings: BoardSettings,
}

impl BoardFile {
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }
    pub fn task_mut(&mut self, id: &str) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }
    /// Зависимости задачи выполнены (неизвестные id считаются выполненными: задачу удалили).
    pub fn deps_done(&self, t: &Task) -> bool {
        t.deps.iter().all(|d| self.task(d).is_none_or(|x| x.status == "done"))
    }
    /// Задачи по id — для проходов по всей доске без линейного поиска на каждую задачу.
    pub fn index(&self) -> HashMap<&str, &Task> {
        // Как `task()`: при повторе id — первая задача.
        let mut idx = HashMap::with_capacity(self.tasks.len());
        for t in &self.tasks {
            idx.entry(t.id.as_str()).or_insert(t);
        }
        idx
    }
    /// `deps_done` по готовому индексу (`index()`).
    pub fn deps_done_in(idx: &HashMap<&str, &Task>, t: &Task) -> bool {
        t.deps.iter().all(|d| idx.get(d.as_str()).is_none_or(|x| x.status == "done"))
    }
    /// Почему задача сейчас стоит и не пойдёт сама (её место — внизу колонки); `None` — живая.
    /// Ждущая решения владельца (`blocked`) и готовая фаза (`ready`) — живые: их ждут.
    pub fn dormant(&self, t: &Task) -> Option<String> {
        Self::dormant_with(t, || self.deps_done(t))
    }
    /// `dormant` по готовому индексу (`index()`).
    pub fn dormant_in(idx: &HashMap<&str, &Task>, t: &Task) -> Option<String> {
        Self::dormant_with(t, || Self::deps_done_in(idx, t))
    }
    fn dormant_with(t: &Task, deps_done: impl FnOnce() -> bool) -> Option<String> {
        if t.status == "done" {
            return None;
        }
        if t.frozen {
            return Some(if t.curator { "делает куратор" } else { "заморожена" }.into());
        }
        if t.agtx.is_some() {
            return Some("из agtx: ведётся на доске agtx".into());
        }
        if !deps_done() {
            return Some("ждёт зависимостей".into());
        }
        match t.phase_status.as_deref() {
            Some("exited") => Some(t.blocked_reason.clone().unwrap_or_else(|| "агент остановлен".into())),
            Some("failed") => Some(format!("ошибка: {}", t.blocked_reason.as_deref().unwrap_or("агент упал"))),
            _ => None,
        }
    }
    /// Ключ очереди: важность, ручной порядок, возраст.
    pub fn queue_key(t: &Task) -> (Priority, i64, String) {
        (t.priority, t.order, t.created_at.clone())
    }
    /// Порядок карточек в колонке: живые выше стоящих, дальше — как очередь. Done — свежие выше.
    /// «Стоит ли» считается один раз на задачу (по индексу), не на каждое сравнение.
    pub fn sorted(&self) -> Vec<&Task> {
        let idx = self.index();
        let mut v: Vec<(&Task, bool)> = self.tasks.iter().map(|t| (t, Self::dormant_in(&idx, t).is_some())).collect();
        v.sort_by(|(a, da), (b, db)| Self::card_order(a, *da, b, *db));
        v.into_iter().map(|(t, _)| t).collect()
    }
    /// Порядок карточек: незавершённые (живые, потом стоящие, внутри — очередь), затем Done (свежие
    /// выше). Порядок должен быть полным: прежнее «Done по дате, остальное по очереди» без
    /// разделения групп был нетранзитивным, и `sort_by` (Rust ≥ 1.81) падал паникой на доске со
    /// смесью Done и задач с ручным порядком — `GET /board` рвал соединение («Load failed»).
    pub fn cmp_cards(&self, a: &Task, b: &Task) -> std::cmp::Ordering {
        Self::card_order(a, self.dormant(a).is_some(), b, self.dormant(b).is_some())
    }
    /// `cmp_cards` с уже посчитанным «стоит ли» (`da`, `db`).
    fn card_order(a: &Task, da: bool, b: &Task, db: bool) -> std::cmp::Ordering {
        match (a.status == "done", b.status == "done") {
            (true, true) => b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)),
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (false, false) => (da, (a.priority, a.order, &a.created_at), &a.id).cmp(&(db, (b.priority, b.order, &b.created_at), &b.id)),
        }
    }
    /// Поставить задачу на уровень `level` перед задачей `before` (того же уровня после переноса);
    /// без `before` — в конец уровня. Порядок уровня перенумеровывается шагом 10.
    pub fn set_priority(&mut self, id: &str, level: Priority, before: Option<&str>) -> anyhow::Result<()> {
        if self.task(id).is_none() {
            anyhow::bail!("Задачи {id} нет на доске");
        }
        if let Some(b) = before {
            if b == id {
                anyhow::bail!("before: та же задача");
            }
            if self.task(b).is_none() {
                anyhow::bail!("Задачи {b} нет на доске");
            }
        }
        let mut level_ids: Vec<(i64, String, String)> =
            self.tasks.iter().filter(|t| t.priority == level && t.id != id).map(|t| (t.order, t.created_at.clone(), t.id.clone())).collect();
        level_ids.sort();
        let mut ids: Vec<String> = level_ids.into_iter().map(|(_, _, i)| i).collect();
        let pos = before.and_then(|b| ids.iter().position(|x| x == b)).unwrap_or(ids.len());
        ids.insert(pos, id.to_string());
        for (i, tid) in ids.iter().enumerate() {
            if let Some(t) = self.task_mut(tid) {
                t.priority = level;
                t.order = (i as i64 + 1) * 10;
            }
        }
        Ok(())
    }
    /// Выдать номера задачам без номера: по времени заведения (потом по id), после последнего
    /// выданного. Сколько выдано.
    pub fn ensure_numbers(&mut self) -> usize {
        let max = self.tasks.iter().map(|t| t.number).max().unwrap_or(0);
        self.last_number = self.last_number.max(max);
        let mut fresh: Vec<usize> = (0..self.tasks.len()).filter(|&i| self.tasks[i].number == 0).collect();
        fresh.sort_by(|&a, &b| (&self.tasks[a].created_at, &self.tasks[a].id).cmp(&(&self.tasks[b].created_at, &self.tasks[b].id)));
        for &i in &fresh {
            self.last_number += 1;
            self.tasks[i].number = self.last_number;
        }
        fresh.len()
    }
    /// Следующий номер для новой задачи.
    pub fn next_number(&mut self) -> u64 {
        self.ensure_numbers();
        self.last_number += 1;
        self.last_number
    }
    /// Задача по id или по номеру («12», «#12»).
    pub fn resolve(&self, key: &str) -> Option<&Task> {
        let key = key.trim();
        if let Some(t) = self.task(key) {
            return Some(t);
        }
        let n: u64 = key.strip_prefix('#').unwrap_or(key).trim().parse().ok().filter(|n| *n > 0)?;
        self.tasks.iter().find(|t| t.number == n)
    }
    /// Задачи с префиксом заморозки в заголовке — в настоящую заморозку (префикс снимается).
    /// Сколько перенесено.
    pub fn migrate_frozen_titles(&mut self) -> usize {
        let mut n = 0;
        for t in &mut self.tasks {
            if let Some(clean) = strip_frozen_prefix(&t.title) {
                t.title = clean;
                if t.status != "done" {
                    t.frozen = true;
                }
                n += 1;
            }
        }
        n
    }
    /// Можно ли задачам говорить: `mode` — `read` или `message`.
    pub fn may_talk(&self, from: &str, to: &str, mode: &str) -> bool {
        self.grants.iter().any(|g| {
            let pair = (g.a == from && (g.b == to || g.b == "*")) || (g.a == to && (g.b == from || g.b == "*"));
            pair && (g.mode == "message" || mode == "read")
        })
    }
    /// Собеседники задачи: (id, режим).
    pub fn peers(&self, id: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for t in &self.tasks {
            if t.id == id {
                continue;
            }
            if self.may_talk(id, &t.id, "message") {
                out.insert(t.id.clone(), "message".to_string());
            } else if self.may_talk(id, &t.id, "read") {
                out.insert(t.id.clone(), "read".to_string());
            }
        }
        out
    }
    /// `peers` всех задач доски одним проходом по доступам (не задачи × задачи × доступы).
    pub fn peers_all(&self) -> HashMap<&str, BTreeMap<String, String>> {
        let ids: HashSet<&str> = self.tasks.iter().map(|t| t.id.as_str()).collect();
        let mut out: HashMap<&str, BTreeMap<String, String>> = ids.iter().map(|id| (*id, BTreeMap::new())).collect();
        let mut add = |from: &str, to: &str, mode: &str| {
            if from == to || !ids.contains(to) {
                return;
            }
            if let Some(m) = out.get_mut(from) {
                let e = m.entry(to.to_string()).or_insert_with(|| mode.to_string());
                if mode == "message" {
                    *e = mode.to_string();
                }
            }
        };
        for g in &self.grants {
            let mode = if g.mode == "message" { "message" } else { "read" };
            if g.b == "*" {
                // Доступ «со всеми»: `a` видит всех, и все видят `a`.
                for t in &self.tasks {
                    add(&g.a, &t.id, mode);
                    add(&t.id, &g.a, mode);
                }
            } else {
                add(&g.a, &g.b, mode);
                add(&g.b, &g.a, mode);
            }
        }
        out
    }
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Короткий id: 8 шестнадцатеричных знаков.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_string()
}

pub fn file_path(data_dir: &Path, project_id: &str) -> PathBuf {
    let safe: String = project_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    data_dir.join("boards").join(format!("{safe}.json"))
}

pub fn load(data_dir: &Path, project_id: &str) -> BoardFile {
    let (board, migrated) = read(data_dir, project_id);
    if migrated {
        if let Err(e) = save(data_dir, project_id, &board) {
            tracing::warn!("доска {project_id}: не сохранить после переноса заморозки: {e:#}");
        }
    }
    board
}

/// Доска с диска и признак «перенос старых данных изменил её — надо сохранить».
pub(super) fn read(data_dir: &Path, project_id: &str) -> (BoardFile, bool) {
    let path = file_path(data_dir, project_id);
    let mut board = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("доска {}: файл не читается ({e}), начинаю с пустой; старый — в .bad", path.display());
            let _ = std::fs::copy(&path, path.with_extension("json.bad"));
            BoardFile::default()
        }),
        Err(_) => BoardFile::default(),
    };
    // Заморозка по префиксу заголовка (старая доска agtx) — в настоящую; номера задачам без них.
    let n = board.migrate_frozen_titles();
    let numbered = board.ensure_numbers();
    if n + numbered > 0 {
        tracing::info!("доска {project_id}: заморожено по префиксу заголовка: {n}, выдано номеров: {numbered}");
    }
    (board, n + numbered > 0)
}

/// Слова заморозки в начале заголовка (без учёта регистра).
const FROZEN_WORDS: [&str; 6] = ["заморожено", "заморожена", "заморожен", "frozen", "freezed", "freeze"];

/// Заголовок без префикса заморозки: «[ЗАМОРОЖЕНО] Высота…», «(frozen) …», «ЗАМОРОЖЕНО: …»,
/// «{Frozen} — …». `None` — префикса нет (или после него пусто).
pub fn strip_frozen_prefix(title: &str) -> Option<String> {
    let t = title.trim_start();
    let mut chars = t.chars().peekable();
    let close = match chars.peek() {
        Some('[') => Some(']'),
        Some('(') => Some(')'),
        Some('{') => Some('}'),
        Some('«') => Some('»'),
        Some('<') => Some('>'),
        Some('【') => Some('】'),
        _ => None,
    };
    if close.is_some() {
        chars.next();
    }
    let rest: String = chars.collect();
    let rest = rest.trim_start();
    let lower = rest.to_lowercase();
    let word = FROZEN_WORDS.iter().find(|w| lower.starts_with(*w))?;
    // Тот же префикс в исходной строке: по числу символов (у кириллицы to_lowercase их не меняет).
    let after_raw: String = rest.chars().skip(word.chars().count()).collect();
    let after = match close {
        Some(c) => after_raw.trim_start().strip_prefix(c)?.to_string(),
        // Без скобок — только «ЗАМОРОЖЕНО …» заглавными или «Frozen: …» с двоеточием, чтобы
        // обычный заголовок «Freeze UI on save» не считался замороженным.
        None => {
            let orig: String = rest.chars().take(word.chars().count()).collect();
            let upper = orig.chars().all(|c| !c.is_lowercase());
            let colon = after_raw.trim_start().starts_with(':');
            let boundary = after_raw.chars().next().is_some_and(|c| !c.is_alphanumeric());
            if !boundary || !(upper || colon) {
                return None;
            }
            after_raw
        }
    };
    let clean = after.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '—' | '–' | '.' | '|')).trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

pub fn save(data_dir: &Path, project_id: &str, board: &BoardFile) -> anyhow::Result<()> {
    crate::util::write_json_pretty(&file_path(data_dir, project_id), board)
}

/// Слаг заголовка для ветки и папки: латиница, цифры и `-`, до 40 знаков (кириллица — транслит).
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.to_lowercase().chars() {
        let s: &str = match c {
            'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' | 'ё' | 'э' => "e", 'ж' => "zh", 'з' => "z",
            'и' | 'й' => "i", 'к' => "k", 'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r", 'с' => "s",
            'т' => "t", 'у' => "u", 'ф' => "f", 'х' => "h", 'ц' => "c", 'ч' => "ch", 'ш' => "sh", 'щ' => "sch", 'ы' => "y",
            'ю' => "yu", 'я' => "ya", 'ъ' | 'ь' => "",
            c if c.is_ascii_alphanumeric() => {
                out.push(c);
                continue;
            }
            _ => "-",
        };
        out.push_str(s);
    }
    let mut slug = String::new();
    for part in out.split('-').filter(|p| !p.is_empty()) {
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(part);
    }
    let slug: String = slug.chars().take(40).collect();
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() { "task".into() } else { slug }
}

/// Обрезка по символам с многоточием.
pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut s: String = text.chars().take(max).collect();
    s.push('…');
    s
}
