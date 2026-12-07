//! Типы сводок: токены, время, возвраты, задача, модель, проект, кэш промптов.

use super::*;

/// Кэш промптов одной сессии.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCache {
    pub session: String,
    pub turns: usize,
    /// За все ходы сессии.
    pub ratio: Option<f64>,
    /// За последние `window` ходов.
    pub recent: Option<f64>,
    /// `recent` ниже порога после `minTurns` ходов.
    pub low: bool,
}

/// Сессия с плохим кэшем (страница «Статистика», отчёт за сутки).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CacheWarning {
    /// `None` — куратор.
    pub task: Option<String>,
    pub number: u64,
    pub title: String,
    pub session: String,
    pub turns: usize,
    pub ratio: f64,
}

/// Средняя стоимость законченной задачи данного размера на модели (`model` пусто — все модели).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeStat {
    pub size: String,
    pub model: String,
    pub tasks: u64,
    pub avg_cost: f64,
}

// ---------- сводки ----------

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tok {
    pub turns: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Сумма оценок, $ (только ходы с ценой).
    pub cost: f64,
    /// Ходов без цены (модели других провайдеров).
    pub unpriced: u64,
    /// Из `cost` — настоящая стоимость провайдера («точно»), остальное — оценка.
    pub exact: f64,
    pub exact_turns: u64,
    /// Сумма длительностей ходов.
    pub ms: u64,
}

impl Tok {
    pub fn add(&mut self, t: &Turn) {
        self.turns += 1;
        self.input += t.input;
        self.output += t.output;
        self.cache_read += t.cache_read;
        self.cache_write += t.cache_write;
        match t.cost {
            Some(c) => {
                self.cost += c;
                if t.exact {
                    self.exact += c;
                    self.exact_turns += 1;
                }
            }
            None => self.unpriced += 1,
        }
        self.ms += t.ms;
    }
    pub fn merge(&mut self, o: &Tok) {
        self.turns += o.turns;
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cost += o.cost;
        self.unpriced += o.unpriced;
        self.exact += o.exact;
        self.exact_turns += o.exact_turns;
        self.ms += o.ms;
    }
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
    /// Доля чтения из кэша промптов: cache_read / (input + cache_read + cache_write); `None` — входа нет.
    pub fn cache_ratio(&self) -> Option<f64> {
        cache_ratio(self.input, self.cache_read, self.cache_write)
    }
}

/// Время задачи, мс.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Times {
    /// Агент работает (без ожидания ответа куратора).
    pub work: u64,
    /// Ждёт решения куратора по разрешению.
    pub permit_curator: u64,
    /// Ждёт владельца: разрешение, вопрос, решение после остановки автопути.
    pub owner: u64,
    /// Ждёт ответа куратора в `ask_curator`.
    pub curator: u64,
    /// Переход на запасную модель, лимиты.
    pub failover: u64,
    /// В очереди: место или зависимости.
    pub queue: u64,
    /// Ход закончен, ждёт перехода; сессия закрыта.
    pub idle: u64,
}

impl Times {
    pub(super) fn add(&mut self, wait: &str, ms: u64) {
        match wait {
            "work" => self.work += ms,
            "permitCurator" => self.permit_curator += ms,
            "owner" => self.owner += ms,
            "failover" => self.failover += ms,
            "queue" => self.queue += ms,
            _ => self.idle += ms,
        }
    }
    pub(super) fn merge(&mut self, o: &Times) {
        self.work += o.work;
        self.permit_curator += o.permit_curator;
        self.owner += o.owner;
        self.curator += o.curator;
        self.failover += o.failover;
        self.queue += o.queue;
        self.idle += o.idle;
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Returns {
    pub self_review: u64,
    pub check: u64,
    pub review: u64,
    pub merge: u64,
}

impl Returns {
    pub(super) fn add(&mut self, why: &str) {
        match why {
            RET_SELF_REVIEW => self.self_review += 1,
            RET_CHECK => self.check += 1,
            RET_REVIEW => self.review += 1,
            RET_MERGE => self.merge += 1,
            _ => {}
        }
    }
    pub fn total(&self) -> u64 {
        self.self_review + self.check + self.review + self.merge
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseModel {
    pub phase: String,
    pub model: String,
    #[serde(flatten)]
    pub tok: Tok,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStats {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub kind: Option<String>,
    /// Размер S/M/L по оценке агента.
    pub size: Option<String>,
    /// `done`, `cancelled`, `failed`; `None` — ещё идёт.
    pub outcome: Option<String>,
    pub tokens: Tok,
    pub by_phase_model: Vec<PhaseModel>,
    /// Время по этапам (planning, running, review), мс — от входа в этап до выхода.
    pub phase_ms: BTreeMap<String, u64>,
    pub time: Times,
    pub returns: Returns,
    pub restarts: u64,
    pub recoveries: u64,
    pub model_switches: u64,
    pub failovers: u64,
    pub lines_added: u64,
    pub lines_deleted: u64,
    /// Модель с большей частью токенов.
    pub model: Option<String>,
    pub first_at: i64,
    pub last_at: i64,
    /// Кэш промптов по сессиям задачи (заполняет [`Metrics::task_stats`]).
    pub sessions: Vec<SessionCache>,
    /// Последний возврат или итог «встала»: почему (для отчёта).
    #[serde(skip)]
    pub last_note: Option<String>,
    /// Возвраты по моделям (модель последнего хода до возврата).
    #[serde(skip)]
    pub returns_by_model: BTreeMap<String, Returns>,
    #[serde(skip)]
    pub by_model: BTreeMap<String, Tok>,
    /// Траты по этапу и модели для страницы задачи (`budget.rs`): как `by_phase_model`, но ходы
    /// `running` после возврата — [`PHASE_REWORK`]; по убыванию стоимости.
    #[serde(skip)]
    pub spend: Vec<PhaseModel>,
}

/// Средние на задачу по модели (у задачи считаются её ходы этой моделью).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStat {
    pub model: String,
    /// Вид задачи; `None` — все виды.
    pub kind: Option<String>,
    /// Задач, где модель делала ходы.
    pub tasks: u64,
    /// Из них закончены (done, cancelled, failed) и влиты/закрыты в Done.
    pub finished: u64,
    pub done: u64,
    /// done / finished; `None` — законченных нет.
    pub success_rate: Option<f64>,
    pub avg_tokens: f64,
    pub avg_cost: f64,
    /// Средняя длительность ходов модели на задачу, мс.
    pub avg_ms: f64,
    /// Возвратов на задачу.
    pub avg_returns: f64,
    pub returns: u64,
    pub tokens: Tok,
    /// По этапам: ходы, токены, стоимость.
    pub by_phase: BTreeMap<String, Tok>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub days: i64,
    pub tokens: Tok,
    pub curator: Tok,
    pub tasks: u64,
    pub done: u64,
    pub returns: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Slow {
    pub task: String,
    pub number: u64,
    pub title: String,
    pub phase: String,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStats {
    /// 24 ч, 7 д, 30 д.
    pub windows: Vec<Window>,
    pub days: i64,
    pub models: Vec<ModelStat>,
    pub time: Times,
    pub tokens: Tok,
    pub curator: Tok,
    pub curator_by_wake: BTreeMap<String, Tok>,
    pub wakes: BTreeMap<String, u64>,
    /// Доля куратора в токенах, 0..1.
    pub curator_share: f64,
    pub slowest: Vec<Slow>,
    pub has_data: bool,
    /// Сессии, где кэш промптов почти не работает (за срок `days`).
    pub cache_warnings: Vec<CacheWarning>,
    /// Курс для показа в рублях.
    pub usd_rub: Option<f64>,
}
