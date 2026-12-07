use super::*;

// ---------- настройки ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Strictness {
    /// Общий файл.
    #[default]
    File,
    /// Общая папка (файлы в одной папке).
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedConfig {
    pub avoid_overlap: bool,
    pub strictness: Strictness,
    /// Дольше задача из-за пересечения не ждёт.
    pub max_wait: Duration,
    /// Размеры, которые идут без Planning.
    pub skip_planning_for: Vec<String>,
    /// `skipPlanningFor` задан владельцем явно (иначе — по умолчанию, только при проверках в воротах).
    pub skip_explicit: bool,
    pub preplan_slots: usize,
    /// Потолок одновременных агентов проекта (`maxParallel` проекта); `None` — общий `board.maxParallel`.
    pub max_parallel: Option<usize>,
}

impl Default for SchedConfig {
    fn default() -> Self {
        SchedConfig::from_entry(&Value::Null)
    }
}

impl SchedConfig {
    pub fn from_entry(e: &Value) -> SchedConfig {
        let s = &e[LIVE_KEY];
        let skip = s.get("skipPlanningFor");
        SchedConfig {
            avoid_overlap: s["avoidOverlap"].as_bool().unwrap_or(true),
            strictness: if s["overlapStrictness"].as_str() == Some("dir") { Strictness::Dir } else { Strictness::File },
            max_wait: Duration::from_secs(s["maxWaitMinutes"].as_u64().unwrap_or(DEFAULT_MAX_WAIT_MIN).clamp(1, 7 * 24 * 60) * 60),
            skip_planning_for: match skip.and_then(Value::as_array) {
                Some(a) => a.iter().filter_map(Value::as_str).filter_map(parse_size).map(String::from).collect(),
                None => vec!["S".into()],
            },
            skip_explicit: skip.is_some_and(Value::is_array),
            preplan_slots: s["prePlanSlots"].as_u64().map(|n| n.min(8) as usize).unwrap_or(DEFAULT_PREPLAN),
            max_parallel: s["maxParallel"].as_u64().map(|n| n.clamp(1, 32) as usize),
        }
    }

    pub fn for_project(desk: &Desk, pid: &str) -> SchedConfig {
        super::tuning::entry(desk, pid).map(|e| SchedConfig::from_entry(&e)).unwrap_or_default()
    }

    /// Сколько агентов проекта работает одновременно: свой `maxParallel` проекта или общий.
    pub fn limit(desk: &Desk, pid: &str) -> usize {
        SchedConfig::for_project(desk, pid).max_parallel.unwrap_or(desk.config().board.max_parallel)
    }

    /// Идёт ли задача этого размера без Planning. По умолчанию (`skipPlanningFor` не задан) — только
    /// когда у ворот качества есть проверки: без них единственная страховка — самопроверка агента,
    /// и план перед работой остаётся.
    pub fn skips(&self, size: &str, gate_has_checks: bool) -> bool {
        self.skip_planning_for.iter().any(|s| s == size) && (self.skip_explicit || gate_has_checks)
    }
}

// ---------- поля задачи ----------

fn is_false(b: &bool) -> bool {
    !*b
}

/// Планирование задачи (`Task::sched`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskSched {
    /// Оценка размера панелью (`S`, `M`, `L`), пока у задачи нет своего `Task::size`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_est: Option<String>,
    /// Пути и шаблоны из плана (что задача поменяет).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub touches: Vec<String>,
    /// Что ветка задачи уже поменяла (дифф против базы и незакоммиченное).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub touched: Vec<String>,
    /// Ход Planning идёт в слоте предпланирования (не считается в `maxParallel`).
    #[serde(skip_serializing_if = "is_false")]
    pub preplan: bool,
    /// Задача начинала Running: её пути держат очередь.
    #[serde(skip_serializing_if = "is_false")]
    pub started: bool,
    /// Planning пропущен по размеру.
    #[serde(skip_serializing_if = "is_false")]
    pub skipped_planning: bool,
    /// Видимая причина ожидания в очереди («ждёт #3: пересекаются файлы …», «план готов, ждёт слота»).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wait: Option<String>,
    /// С какого времени задачу держит пересечение (защита от голодания).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_since: Option<String>,
}

impl TaskSched {
    pub fn is_empty(&self) -> bool {
        *self == TaskSched::default()
    }

    /// При заведении задачи: без размера от того, кто завёл, — оценка панели.
    pub fn initial(size: Option<&str>, title: &str, description: &str) -> TaskSched {
        let size_est = size.and_then(parse_size).is_none().then(|| estimate_size(title, description).to_string());
        TaskSched { size_est, ..TaskSched::default() }
    }
}

/// Размер задачи: свой (`Task::size`), иначе оценка панели.
pub fn size_of(t: &Task) -> Option<String> {
    t.size.clone().filter(|s| !s.is_empty()).or_else(|| t.sched.size_est.clone())
}
