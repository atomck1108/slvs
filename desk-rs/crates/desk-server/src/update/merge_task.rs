//! Обновление поверх своих правок: если в клоне есть свои коммиты, а `origin/<ветка>` ушёл вперёд,
//! «Обновить» не сливает в рабочее дерево клона, а заводит задачу доски «Обновление до …»
//! (`board/selfproj.rs`): агент сливает origin в worktree задачи, спорные конфликты выносит
//! пользователю вопросом, дальше — обычные гейты и слияние в ветку клона. Ставится влитое только
//! следующим нажатием «Установить» — само ничего не ставится.
//!
//! Слияние проверяется заранее `git merge-tree --write-tree` (рабочее дерево и индекс не трогает):
//! чисто — агенту не о чем спрашивать; конфликты — список файлов и правило вопросов.

use super::*;

/// `DATA_DIR/update-task.json` — задача обновления, заведённая кнопкой.
pub const TASK_FILE: &str = "update-task.json";

/// Как сольётся origin с веткой клона (без изменений на диске).
#[derive(Debug, Clone, PartialEq)]
pub enum MergePreview {
    Clean,
    /// Файлы с конфликтом.
    Conflicts(Vec<String>),
    /// Проверить заранее не вышло (старый git без `merge-tree --write-tree` и т. п.).
    Unknown(String),
}

/// Всё, что нужно для задачи обновления.
#[derive(Debug, Clone)]
pub struct UpdatePlan {
    pub branch: String,
    pub repo: String,
    /// `origin/<ветка>`.
    pub target: String,
    pub current: String,
    pub commits: Vec<UpdateCommit>,
    pub count: usize,
    pub local_commits: Vec<UpdateCommit>,
    pub local_count: usize,
    pub preview: MergePreview,
}

/// Чем кончился запуск «Обновить».
#[derive(Debug, Clone)]
pub enum Applied {
    /// Слияние в клон (fast-forward или ничего) и сборка в фоне.
    Build,
    /// Свои правки и новое в origin: нужна задача обновления (рабочее дерево клона не тронуто).
    Task(UpdatePlan),
}

/// Запись о задаче обновления.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTaskRecord {
    pub project: String,
    pub task: String,
    pub target: String,
    pub from: String,
    /// Секунды Unix.
    pub created: i64,
}

/// Задача обновления для панели.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTaskView {
    pub project: String,
    pub id: String,
    pub number: u64,
    pub title: String,
    pub target: String,
    /// running | blocked | merged | cancelled
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Состояние задачи обновления по её статусу на доске и тому, влита ли ветка.
pub fn task_state(status: &str, phase_status: Option<&str>, merged: bool) -> &'static str {
    match status {
        "done" if merged => "merged",
        "done" => "cancelled",
        _ if matches!(phase_status, Some("blocked" | "failed" | "exited")) => "blocked",
        _ => "running",
    }
}

/// `git merge-tree --write-tree --name-only HEAD origin/<ветка>`: код 0 — чисто, 1 — конфликты
/// (после OID дерева — имена файлов).
pub async fn preview_merge(repo: &Path, branch: &str) -> MergePreview {
    let remote = format!("refs/remotes/origin/{branch}");
    match git(repo, &["merge-tree", "--write-tree", "--name-only", "--no-messages", "HEAD", &remote], Duration::from_secs(60)).await {
        Ok(_) => MergePreview::Clean,
        Err(e) => match e.downcast_ref::<crate::git::CmdError>() {
            Some(c) if c.stderr.trim().is_empty() && !c.stdout.trim().is_empty() => {
                let mut files: Vec<String> = c.stdout.lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                files.dedup();
                MergePreview::Conflicts(files)
            }
            _ => MergePreview::Unknown(first_lines(&format!("{e:#}"), 2)),
        },
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

fn list(commits: &[UpdateCommit], total: usize) -> String {
    let mut s: String = commits.iter().map(|c| format!("- {} {}\n", short(&c.sha), c.subject)).collect();
    if total > commits.len() {
        s.push_str(&format!("- … и ещё {}\n", total - commits.len()));
    }
    s
}

/// Правило для конфликтов: агент сам совмещает обе стороны; вопрос пользователю — только когда совместить нельзя.
pub const CONFLICT_RULES: &str = "Конфликты разреши сам и совмести обе стороны: правка пользователя должна продолжать делать то, что делала, а новая версия — давать своё новое \
(перенеси правку пользователя на новый код, если его переписали или перенесли; адаптируй под новые имена и API; соседние независимые правки сохрани обе). \
Пользователь может менять что угодно — ядро, интерфейс, промпты; его намерение важнее буквы его кода. \
Только если оба намерения взаимоисключающие и совместить их нельзя — задай пользователю вопрос (AskUserQuestion; без него — ask_curator) \
с вариантами «Оставить моё» (что останется и что из новой версии пропадёт), «Взять новое» (что получится, какая правка пользователя уйдёт) и «Совместить так: …» (кратко как совместить и что получится), и сделай по ответу. \
В отчёте перечисли, что и как совместил в каждом конфликтном месте.";

/// Заголовок, описание и критерии задачи обновления.
pub fn task_text(p: &UpdatePlan) -> (String, String, String) {
    let b = &p.branch;
    let title = format!("Обновление до {} ({b})", short(&p.target));
    let check = match &p.preview {
        MergePreview::Clean => "Проверка заранее (git merge-tree): origin сливается без конфликтов — правки не пересекаются, вопросы пользователю не нужны. Просто закоммить слияние.".to_string(),
        MergePreview::Conflicts(files) => format!(
            "Проверка заранее (git merge-tree): конфликты в файлах: {}.\n{CONFLICT_RULES}",
            if files.is_empty() { "(список не получен)".to_string() } else { files.join(", ") }
        ),
        MergePreview::Unknown(why) => format!("Проверить слияние заранее не вышло ({why}). Если будут конфликты: {CONFLICT_RULES}"),
    };
    let description = format!(
        "«Обновить»: в origin/{b} новая версия, а в {b} есть свои правки пользователя — origin сливается в ветку этой задачи (worktree), рабочее дерево клона установки ({repo}) не трогается.\n\n\
Новое в origin/{b} ({count}):\n{new}\nПравки пользователя ({local_count}):\n{local}\n\
Что сделать:\n\
1. В worktree задачи: `git merge --no-edit {target}` (это origin/{b}, уже получен проверкой; если коммита нет — `git fetch origin {b}`). Без rebase, reset и force.\n\
2. {check}\n\
3. Правки пользователя остаются обычными коммитами его ветки; прогони проверки проекта.\n\
4. Установка — не здесь: после слияния задачи в панели появится «Установить», ставит пользователь сам.",
        repo = p.repo,
        count = p.count,
        new = list(&p.commits, p.count),
        local_count = p.local_count,
        local = list(&p.local_commits, p.local_count),
        target = p.target,
    );
    let acceptance = format!(
        "- origin/{b} ({}) влит в ветку задачи merge-коммитом, история не переписана;\n\
- правки пользователя работают и поверх новой версии (совмещены), кроме мест, где он сам выбрал «Взять новое»;\n\
- маркеров конфликта нет; в отчёте — что и как совмещено в каждом конфликтном месте;\n\
- проверки проекта зелёные.",
        short(&p.target)
    );
    (title, description, acceptance)
}

impl Updater {
    pub fn update_task(&self) -> Option<UpdateTaskRecord> {
        self.read_json(TASK_FILE)
    }

    pub fn set_update_task(&self, r: Option<&UpdateTaskRecord>) {
        match r {
            Some(r) => self.write_json(TASK_FILE, r),
            None => {
                let _ = std::fs::remove_file(self.data_dir.join(TASK_FILE));
            }
        }
    }
}
