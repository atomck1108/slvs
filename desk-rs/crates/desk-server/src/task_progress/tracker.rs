use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};

use super::cache::{read_task_dir, CachedTranscript};
use super::compute::{compute, stage_index, AgentView, TaskSnap};
use super::parse::plan_steps;
use super::paths::{find_project_dir, latest_transcript};
use super::transcript::Marker;
use super::{ProgressItem, SelfEstimate, TaskProgress, SELF_STALE_SECS, TAIL_BYTES};
use crate::types::AgtxTask;

fn signature(items: &[ProgressItem]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for i in items {
        i.text.hash(&mut h);
    }
    h.finish()
}

/// Память задачи между пересчётами: максимум шкалы и последняя самооценка.
#[derive(Debug, Clone, Default)]
pub(super) struct TaskMemory {
    best: u8,
    stage: u8,
    signature: Option<u64>,
    estimate: Option<Marker>,
    previous: Option<u8>,
}

impl TaskMemory {
    /// Не даёт шкале откатиться, пока список задач тот же и фаза не вернулась назад.
    pub(super) fn settle(&mut self, p: &mut TaskProgress) {
        let stage = stage_index(&p.stage);
        let sig = (p.source == "todos").then(|| signature(&p.items));
        let rewritten = sig.is_some() && self.signature.is_some() && sig != self.signature;
        if stage < self.stage || rewritten || p.percent >= self.best {
            self.best = p.percent;
        } else {
            p.percent = self.best;
        }
        self.stage = stage;
        if sig.is_some() {
            self.signature = sig;
        }
    }

    /// Самооценка: новее — заменяет прежнюю; понижение видно (`lowered`).
    pub(super) fn estimate(&mut self, marker: Option<&Marker>, active: bool, now: DateTime<Utc>) -> Option<SelfEstimate> {
        if let Some(m) = marker {
            let newer = match (&self.estimate, m.at) {
                (None, _) => true,
                (Some(old), Some(at)) => old.at.is_none_or(|o| at > o),
                (Some(old), None) => old != m,
            };
            if newer && self.estimate.as_ref() != Some(m) {
                self.previous = self.estimate.as_ref().map(|o| o.percent);
                self.estimate = Some(m.clone());
            }
        }
        let m = self.estimate.as_ref()?;
        let age = m.at.map(|t| (now - t).num_seconds().max(0)).unwrap_or(0);
        Some(SelfEstimate {
            percent: m.percent,
            note: m.note.clone(),
            at: m.at.map(|t| t.to_rfc3339()).unwrap_or_default(),
            age_secs: age,
            stale: active && age > SELF_STALE_SECS,
            lowered: self.previous.is_some_and(|p| m.percent < p),
            previous: self.previous,
        })
    }
}

#[derive(Default)]
struct Inner {
    /// Последний снимок доски по проекту: какие задачи.
    boards: HashMap<String, Vec<TaskSnap>>,
    transcripts: HashMap<PathBuf, CachedTranscript>,
    memory: HashMap<String, TaskMemory>,
    results: HashMap<String, BTreeMap<String, TaskProgress>>,
}

/// Прогресс всех досок: снимки задач приходят из `board_state`, расчёт — в фоне.
pub struct ProgressTracker {
    config_dir: PathBuf,
    inner: Mutex<Inner>,
}

impl ProgressTracker {
    /// `config_dir` — папка Claude Code (`CLAUDE_CONFIG_DIR` или `~/.claude`).
    pub fn new(config_dir: PathBuf) -> ProgressTracker {
        ProgressTracker { config_dir, inner: Mutex::new(Inner::default()) }
    }

    /// Снимок доски: быстро, без чтения файлов.
    pub fn observe(&self, project: &str, tasks: &[AgtxTask]) {
        let snaps = tasks.iter().map(TaskSnap::from).collect();
        self.inner.lock().unwrap().boards.insert(project.to_string(), snaps);
    }

    /// Готовый прогресс задач проекта.
    pub fn get(&self, project: &str) -> BTreeMap<String, TaskProgress> {
        self.inner.lock().unwrap().results.get(project).cloned().unwrap_or_default()
    }

    /// Пересчитывает всё (блокирующий ввод-вывод: звать из `spawn_blocking`). Возвращает проекты,
    /// у которых что-то видимое поменялось.
    pub fn refresh(&self, now: DateTime<Utc>) -> Vec<String> {
        let (boards, mut transcripts) = {
            let mut g = self.inner.lock().unwrap();
            (g.boards.clone(), std::mem::take(&mut g.transcripts))
        };
        let mut used = HashSet::new();
        let views: Vec<Vec<AgentView>> =
            boards.values().map(|tasks| tasks.iter().map(|t| self.read_agent(t, &mut transcripts, &mut used)).collect()).collect();
        transcripts.retain(|p, _| used.contains(p));
        let mut changed = Vec::new();
        let mut g = self.inner.lock().unwrap();
        g.transcripts = transcripts;
        for ((project, tasks), board_views) in boards.iter().zip(views) {
            let mut out = BTreeMap::new();
            for (t, view) in tasks.iter().zip(board_views) {
                let mut p = compute(t, &view, now);
                let mem = g.memory.entry(format!("{project}:{}", t.id)).or_default();
                mem.settle(&mut p);
                // Пока идёт инструмент (долгий `cargo test`), самооценка не устаревает: агент работает.
                let active = p.activity == "thinking";
                p.self_estimate = mem.estimate(view.marker.as_ref(), active, now);
                out.insert(t.id.clone(), p);
            }
            let before = g.results.get(project);
            if before.is_none_or(|b| !same_visible(b, &out)) {
                changed.push(project.clone());
            }
            g.results.insert(project.clone(), out);
        }
        changed
    }

    fn read_agent(
        &self,
        t: &TaskSnap,
        cache: &mut HashMap<PathBuf, CachedTranscript>,
        used: &mut HashSet<PathBuf>,
    ) -> AgentView {
        let mut view = AgentView::default();
        let Some(wt) = t.worktree_path.as_deref().filter(|w| !w.is_empty()) else { return view };
        if t.status == "backlog" || t.status == "done" {
            return view;
        }
        if let Some(path) = find_project_dir(&self.config_dir.join("projects"), wt).and_then(|d| latest_transcript(&d)) {
            let entry = cache.entry(path.clone()).or_default();
            if let Err(e) = entry.refresh(&path, TAIL_BYTES) {
                tracing::debug!("прогресс: {}: {e}", path.display());
            }
            used.insert(path.clone());
            let st = &entry.state;
            // `TodoWrite` новее задач — берём его; иначе файлы задач (полнее хвоста транскрипта).
            view.todos = if st.todo_newer() {
                st.todo_list()
            } else {
                let sid = path.file_stem().unwrap_or_default();
                read_task_dir(&self.config_dir.join("tasks").join(sid)).or_else(|| st.todo_list())
            };
            view.plan = st.plan().cloned();
            view.last = st.last.clone();
            view.last_at = st.last_at.or_else(|| std::fs::metadata(&path).ok()?.modified().ok().map(DateTime::<Utc>::from));
            view.marker = st.markers.last().cloned();
        }
        if view.todos.is_none() && view.plan.is_none() {
            if let Ok(md) = std::fs::read_to_string(Path::new(wt).join(".agtx").join("plan.md")) {
                let steps = plan_steps(&md);
                view.plan = (!steps.is_empty()).then_some(steps);
            }
        }
        view
    }
}

/// Поменялось ли то, что видно на карточке (время пересчёта не в счёт).
fn same_visible(a: &BTreeMap<String, TaskProgress>, b: &BTreeMap<String, TaskProgress>) -> bool {
    let strip = |p: &TaskProgress| {
        let mut p = p.clone();
        p.updated_at.clear();
        p.idle_secs = p.idle_secs.map(|s| s / 60);
        if let Some(e) = &mut p.self_estimate {
            e.age_secs /= 60;
        }
        p
    };
    a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| strip(v) == strip(w)))
}
