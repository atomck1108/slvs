//! Хранилище: журнал событий проекта на диске и в памяти, запись и выдача снимков.

use super::*;

/// Что запись доски дала метрикам: события и замеры диффа (считается под замком доски, пишется после).
pub struct Observed {
    recs: Vec<Rec>,
    jobs: Vec<(String, String, String, String)>,
}

impl Observed {
    pub fn of(old: &BoardFile, new: &BoardFile) -> Observed {
        Observed { recs: changes(old, new, now_millis()), jobs: diff_jobs(old, new) }
    }
}

// ---------- хранилище ----------

pub struct Metrics {
    dir: PathBuf,
    /// Загруженные журналы проектов.
    cache: Mutex<HashMap<String, Arc<Mutex<Journal>>>>,
    /// Цены моделей и настройки учёта (`prices.rs`); правятся на лету.
    cost: Mutex<super::super::prices::CostSettings>,
}

/// Журнал проекта в памяти и траты задач по нему (по текущим ценам; `None` — ещё не считались или
/// цены сменились).
struct Journal {
    recs: Vec<Rec>,
    spent: Option<HashMap<String, f64>>,
}

impl Journal {
    /// Дописать события; траты задач досчитываются по новым ходам.
    fn extend(&mut self, recs: Vec<Rec>, cost: &super::super::prices::CostSettings) {
        if let Some(spent) = &mut self.spent {
            add_spent(spent, &recs, cost);
        }
        self.recs.extend(recs);
    }
}

/// Сумма цен ходов по задачам (как `tokens.cost` свёртки), в порядке журнала.
fn add_spent(spent: &mut HashMap<String, f64>, recs: &[Rec], cost: &super::super::prices::CostSettings) {
    for r in recs {
        if let Ev::Turn(t) = &r.ev {
            if let (Some(id), Some(c)) = (&t.task, cost.turn_cost(t)) {
                *spent.entry(id.clone()).or_insert(0.0) += c;
            }
        }
    }
}

/// Замок, переживающий панику другого потока (журнал — только данные).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Строки журнала для файла: по строке JSON на событие.
fn jsonl(recs: &[Rec]) -> String {
    recs.iter().filter_map(|r| serde_json::to_string(r).ok()).map(|l| l + "\n").collect()
}

/// Дописать `body` в конец файла журнала (каталог создаётся).
fn append_file(file: &Path, body: &str) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(file)?.write_all(body.as_bytes())
}

pub(crate) fn safe(pid: &str) -> String {
    pid.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

impl Metrics {
    pub fn new(data_dir: &Path) -> Metrics {
        Metrics { dir: data_dir.join("metrics"), cache: Mutex::new(HashMap::new()), cost: Mutex::new(super::super::prices::CostSettings::load(data_dir)) }
    }

    pub fn cost(&self) -> super::super::prices::CostSettings {
        lock(&self.cost).clone()
    }

    /// Новые цены: траты задач пересчитаются при следующем запросе.
    pub fn set_cost(&self, s: super::super::prices::CostSettings) {
        *lock(&self.cost) = s;
        let journals: Vec<_> = lock(&self.cache).values().cloned().collect();
        for j in journals {
            lock(&j).spent = None;
        }
    }

    /// Размер задачи S/M/L (оценка агента на Planning).
    pub fn set_size(&self, pid: &str, task: &str, size: &str) {
        self.record(pid, Ev::Size { task: task.into(), size: size.into() });
    }

    /// Файл журнала: доска — `metrics/<проект>.jsonl`, траты вне доски ([`OTHER`]) — `metrics/other/<проект>.jsonl`.
    fn file(&self, key: &str) -> PathBuf {
        match key.strip_prefix(OTHER) {
            Some(pid) => self.dir.join("other").join(format!("{}.jsonl", safe(pid))),
            None => self.dir.join(format!("{}.jsonl", safe(key))),
        }
    }

    /// Ход вне доски (чат панели, служебный вызов модели) — в журнал трат проекта вне доски, не в
    /// журнал доски: иначе статистика доски сочла бы его ходом куратора.
    pub fn record_other(&self, pid: &str, turn: Turn) {
        self.record(&format!("{OTHER}{pid}"), Ev::Turn(turn));
    }

    /// Журнал трат вне доски со стоимостью ходов по текущим ценам.
    pub fn snapshot_other(&self, pid: &str) -> Vec<Rec> {
        self.snapshot(&format!("{OTHER}{pid}"))
    }

    /// Проекты с журналом на диске: (доска, вне доски) — имена файлов без `.jsonl`.
    pub fn journals(&self) -> (Vec<String>, Vec<String>) {
        let stems = |dir: &Path| -> Vec<String> {
            let mut out: Vec<String> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.file_name().to_str()?.strip_suffix(".jsonl").map(String::from))
                .collect();
            out.sort();
            out
        };
        (stems(&self.dir), stems(&self.dir.join("other")))
    }

    fn events(&self, pid: &str) -> Arc<Mutex<Journal>> {
        let mut cache = lock(&self.cache);
        cache.entry(pid.to_string()).or_insert_with(|| Arc::new(Mutex::new(Journal { recs: self.load(pid), spent: None }))).clone()
    }

    /// Журнал с диска; непонятные строки (новые виды событий, оборванная запись) пропускаются.
    fn load(&self, pid: &str) -> Vec<Rec> {
        let file = self.file(pid);
        let Ok(text) = std::fs::read_to_string(&file) else { return vec![] };
        let mut recs: Vec<Rec> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        if text.len() as u64 > COMPACT_BYTES {
            let from = now_millis() - KEEP_DAYS * DAY_MS;
            recs.retain(|r| r.t >= from);
            if crate::util::write_atomic(&file, jsonl(&recs)).is_err() {
                tracing::warn!("метрики {pid}: журнал не сжат");
            }
        }
        recs
    }

    /// Дописать события в журнал проекта.
    pub fn append(&self, pid: &str, recs: Vec<Rec>) {
        if recs.is_empty() {
            return;
        }
        let events = self.events(pid);
        let mut events = lock(&events);
        if let Err(e) = append_file(&self.file(pid), &jsonl(&recs)) {
            tracing::warn!("метрики {pid}: {e}");
        }
        events.extend(recs, &self.cost());
    }

    pub fn record(&self, pid: &str, ev: Ev) {
        self.append(pid, vec![Rec { t: now_millis(), ev }]);
    }

    /// Возврат задачи на доработку ([`RET_SELF_REVIEW`], [`RET_CHECK`], [`RET_REVIEW`], [`RET_MERGE`]).
    pub fn ret(&self, pid: &str, task: &str, why: &str, note: &str) {
        self.record(pid, Ev::Ret { task: task.into(), why: why.into(), note: super::super::store::clip(note, 300) });
    }

    pub fn outcome(&self, pid: &str, task: &str, outcome: &str) {
        self.record(pid, Ev::Outcome { task: task.into(), outcome: outcome.into() });
    }

    pub fn wake(&self, pid: &str, why: &str) {
        self.record(pid, Ev::Wake { why: why.into() });
    }

    pub fn wait(&self, pid: &str, task: &str, why: &str, took: std::time::Duration) {
        self.record(pid, Ev::Wait { task: task.into(), why: why.into(), ms: took.as_millis() as u64 });
    }

    /// Вид задачи для маршрутизатора (например `bug`, `feature`, `docs`).
    pub fn set_kind(&self, pid: &str, task: &str, kind: &str) {
        self.record(pid, Ev::Kind { task: task.into(), kind: kind.into() });
    }

    /// Запись доски: события изменений; дифф ветки замеряется в фоне.
    pub fn observe(&self, pid: &str, seen: Observed) {
        let Observed { recs, jobs } = seen;
        self.append(pid, recs);
        if jobs.is_empty() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        let (file, pid) = (self.file(pid), pid.to_string());
        let events = self.events(&pid);
        rt.spawn(async move {
            for (task, repo, base, branch) in jobs {
                if let Some((add, del)) = diff_lines(Path::new(&repo), &base, &branch).await.filter(|(a, d)| a + d > 0) {
                    let rec = Rec { t: now_millis(), ev: Ev::Diff { task, add, del } };
                    let mut ev = lock(&events);
                    let _ = append_file(&file, &jsonl(std::slice::from_ref(&rec)));
                    ev.recs.push(rec); // замер диффа — не ход: тратам задач не мешает
                }
            }
        });
    }

    /// Журнал со стоимостью ходов по текущим ценам.
    pub fn snapshot(&self, pid: &str) -> Vec<Rec> {
        let mut recs = lock(&self.events(pid)).recs.clone();
        super::super::prices::price_recs(&self.cost(), &mut recs);
        recs
    }

    /// Потрачено задачами проекта, $ (по текущим ценам): копится по мере записи ходов, журнал
    /// целиком проходится только после загрузки или смены цен.
    pub fn spent_by_task(&self, pid: &str) -> HashMap<String, f64> {
        let events = self.events(pid);
        let mut j = lock(&events);
        if j.spent.is_none() {
            let mut spent = HashMap::new();
            add_spent(&mut spent, &j.recs, &self.cost());
            j.spent = Some(spent);
        }
        j.spent.clone().unwrap_or_default()
    }

    /// Сводка задачи за всё время: копируются и оцениваются только её события.
    pub fn task_stats(&self, pid: &str, task: &str) -> TaskStats {
        let mut recs: Vec<Rec> = lock(&self.events(pid)).recs.iter().filter(|r| r.ev.task() == Some(task)).cloned().collect();
        let cost = self.cost();
        super::super::prices::price_recs(&cost, &mut recs);
        task_stats_of(&recs, task, &cost.cache, now_millis())
    }

    /// Потрачено задачей, $ (по текущим ценам; настоящая стоимость — как записана).
    pub fn task_spent(&self, pid: &str, task: &str) -> f64 {
        self.task_stats(pid, task).tokens.cost
    }

    /// Средняя стоимость законченных задач по размеру и модели с момента `since`.
    pub fn size_stats(&self, pid: &str, since: i64) -> Vec<SizeStat> {
        size_stats_of(&fold(&self.snapshot(pid), since, now_millis()))
    }

    /// Успех, средние токены, стоимость и время по моделям (и по виду задачи, и по фазам) с момента
    /// `since` (мс). Для маршрутизатора моделей.
    pub fn model_stats(&self, pid: &str, since: i64) -> Vec<ModelStat> {
        model_stats_of(&fold(&self.snapshot(pid), since, now_millis()))
    }

    /// Страница «Статистика» проекта: итоги за 24 ч / 7 д / 30 д и подробности за `days`.
    pub fn project_stats(&self, pid: &str, days: i64) -> ProjectStats {
        let (recs, now) = (self.snapshot(pid), now_millis());
        let mut p = project_stats_of(&recs, days, now);
        let cfg = self.cost();
        p.cache_warnings = cache_warnings(&fold(&recs, now - p.days * DAY_MS, now), &cfg.cache);
        p.usd_rub = cfg.rate();
        p
    }
}
