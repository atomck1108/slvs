use super::*;

// ---------- решение очереди ----------

/// Задача уже начинала Running (её пути держат другие; сама не ждёт пересечений).
pub fn is_started(t: &Task) -> bool {
    t.sched.started || t.status == "review" || t.history.iter().any(|h| h.kind == "phase" && matches!(h.text.as_str(), "running" | "resume" | "review"))
}

fn same_repo(a: &Task, b: &Task, default_repo: Option<&str>) -> bool {
    a.repo.as_deref().or(default_repo) == b.repo.as_deref().or(default_repo)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    Go,
    /// Ждать: видимая причина.
    Hold(String),
    /// Ждала дольше предела — запускать с предупреждением.
    Override(String),
}

/// Можно ли задаче `t` начать фазу `phase` рядом с идущими. `files` — файлы репозиториев.
pub fn gate(cfg: &SchedConfig, b: &BoardFile, t: &Task, phase: &str, default_repo: Option<&str>, files: &HashMap<String, Arc<Vec<String>>>, now: chrono::DateTime<chrono::Utc>) -> Gate {
    if !cfg.avoid_overlap || !matches!(phase, "running" | "resume") || is_started(t) {
        return Gate::Go;
    }
    let mine = estimate(t);
    if mine.is_empty() {
        return Gate::Go;
    }
    let repo_files: &[String] = t.repo.as_deref().or(default_repo).and_then(|r| files.get(r)).map_or(&[], |v| v.as_slice());
    let mut with: Vec<u64> = Vec::new();
    let mut items: Vec<String> = Vec::new();
    for h in b.tasks.iter().filter(|h| h.id != t.id && matches!(h.status.as_str(), "running" | "review") && !h.frozen && is_started(h) && same_repo(h, t, default_repo)) {
        // Идущая задача держит только то, что поменяла или объявила: ревью и отчёты без правок
        // (пути лишь упомянуты в описании) никого не задерживают.
        let common = overlap(&mine, &held(h), repo_files, cfg.strictness);
        if !common.is_empty() {
            with.push(h.number);
            for c in common {
                if !items.contains(&c) && items.len() < 3 {
                    items.push(c);
                }
            }
        }
    }
    if with.is_empty() {
        return Gate::Go;
    }
    let nums = with.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", ");
    let since = t.sched.held_since.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|s| s.with_timezone(&chrono::Utc));
    if since.is_some_and(|s| (now - s).to_std().unwrap_or_default() >= cfg.max_wait) {
        return Gate::Override(format!(
            "ждала дольше {} мин — запускаю, несмотря на пересечение с {nums} ({}); конфликты разрешит синхронизация с базой перед слиянием",
            cfg.max_wait.as_secs() / 60,
            items.join(", ")
        ));
    }
    Gate::Hold(format!("ждёт {nums}: пересекаются файлы {}", items.join(", ")))
}

/// Активные задачи (Planning, Running, Review; не заморожены, не под куратором), чьи пути
/// пересекаются с путями `t`: номер и общие файлы. Для подсказки куратору при заведении задачи —
/// добавить работу в идущую задачу, а не заводить вторую, которая будет ждать первую.
pub fn related_active(b: &BoardFile, t: &Task, default_repo: Option<&str>, files: &HashMap<String, Arc<Vec<String>>>, strict: Strictness) -> Vec<(u64, Vec<String>)> {
    let mine = estimate(t);
    if mine.is_empty() {
        return vec![];
    }
    let repo_files: &[String] = t.repo.as_deref().or(default_repo).and_then(|r| files.get(r)).map_or(&[], |v| v.as_slice());
    b.tasks
        .iter()
        .filter(|h| h.id != t.id && matches!(h.status.as_str(), "planning" | "running" | "review") && !h.frozen && !h.curator && same_repo(h, t, default_repo))
        .filter_map(|h| {
            let common = overlap(&mine, &estimate(h), repo_files, strict);
            (!common.is_empty()).then_some((h.number, common))
        })
        .collect()
}

/// Задачи, у которых идёт ход в обычных местах (без предпланирования): это и есть `maxParallel`.
pub fn running_used(b: &BoardFile) -> usize {
    b.tasks.iter().filter(|t| t.phase_status.as_deref() == Some("working") && !t.sched.preplan).count()
}

/// Ходов в слотах предпланирования.
pub fn preplan_used(b: &BoardFile) -> usize {
    b.tasks.iter().filter(|t| t.phase_status.as_deref() == Some("working") && t.sched.preplan).count()
}

/// Ждёт в очереди и может стартовать, когда позволят места: ждёт фазу, не заморожена, не из agtx,
/// зависимости готовы.
pub(super) fn waiting(b: &BoardFile, t: &Task) -> bool {
    t.pending_phase.is_some() && t.agtx.is_none() && !t.frozen && b.deps_done(t)
}
