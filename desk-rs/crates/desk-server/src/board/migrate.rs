//! Переезд с agtx: при первом запуске своей доски задачи прежней доски agtx проекта один раз
//! переносятся в неё (`import_all`, читает сам `agtx mcp-serve`, если agtx ещё установлен), а
//! начатые там задачи сразу становятся своими (`adopt_agtx`).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::types::AgtxTask;
use crate::Desk;

use super::store::{self, AgtxOrigin, HistoryEntry, Task};

/// Задача agtx → задача своей доски.
pub fn from_agtx(t: &AgtxTask, agtx_project: &str, repo: Option<(&str, &str)>) -> Task {
    let now = store::now();
    let started = t.status != "backlog";
    // «[ЗАМОРОЖЕНО] …» на доске agtx — настоящая заморозка, без префикса в заголовке.
    let unfrozen = store::strip_frozen_prefix(&t.title);
    Task {
        id: store::new_id(),
        frozen: unfrozen.is_some() && t.status != "done",
        title: unfrozen.unwrap_or_else(|| t.title.clone()),
        description: t.description.clone().unwrap_or_default(),
        status: t.status.clone(),
        repo: repo.map(|(_, p)| p.to_string()),
        repo_name: repo.map(|(n, _)| n.to_string()),
        branch: t.branch.clone(),
        worktree: t.worktree_path.clone(),
        pr_number: t.pr_number,
        pr_url: t.pr_url.clone(),
        phase_status: t.phase_status.clone(),
        blocked_reason: t.blocked_reason.clone(),
        redmine: crate::redmine_board::redmine_of(t),
        created_at: now.clone(),
        updated_at: t.updated_at.clone().unwrap_or(now.clone()),
        source: "agtx".into(),
        agtx_ref: Some(t.id.clone()),
        agtx: (started && t.status != "done").then(|| AgtxOrigin { project_id: agtx_project.to_string(), task_id: t.id.clone() }),
        history: vec![HistoryEntry { at: now, kind: "import".into(), text: format!("из agtx (задача {})", t.id) }],
        ..Task::default()
    }
}

/// Доска agtx для импорта: репозиторий (имя, папка), id проекта панели у agtx, задачи.
pub struct AgtxBoard {
    pub repo: Option<(String, String)>,
    pub origin: String,
    pub tasks: Vec<AgtxTask>,
}

/// Перенести задачи agtx в доску проекта (один раз).
pub fn import(desk: &Desk, pid: &str, boards: &[AgtxBoard]) -> anyhow::Result<usize> {
    desk.board.update(pid, |b| {
        if b.imported_agtx {
            return 0;
        }
        let mut n = 0;
        for board in boards {
            for t in &board.tasks {
                let mut task = from_agtx(t, &board.origin, board.repo.as_ref().map(|(a, p)| (a.as_str(), p.as_str())));
                task.number = b.next_number();
                b.tasks.push(task);
                n += 1;
            }
        }
        b.imported_agtx = true;
        n
    })
}

/// Импорт по всем проектам со своей доской: задачи читает сам `agtx mcp-serve`, если agtx
/// установлен и знает папку прежней доски.
pub async fn import_all(desk: Arc<Desk>) {
    let pending: Vec<String> = desk.config().project_ids().into_iter().filter(|pid| super::native(&desk.config(), pid) && !desk.board.get(pid).imported_agtx).collect();
    if pending.is_empty() {
        return;
    }
    let Some(program) = agtx_program(&*desk.env) else { return };
    let local_bin = desk.env.home().join(".local").join("bin");
    let path = std::iter::once(local_bin.to_string_lossy().into_owned()).chain(desk.env.var("PATH")).collect::<Vec<_>>().join(":");
    let mut reader = match AgtxReader::start(&program, &path).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("импорт из agtx: {e:#}");
            return;
        }
    };
    for p in desk.config().projects.clone() {
        let Some(dir) = p.agtx.clone().filter(|_| pending.contains(&p.id)) else { continue };
        let Ok(Some(tasks)) = reader.tasks(&dir).await else { continue };
        let repo = Some((super::dir_name(&dir), dir));
        match import(&desk, &p.id, &[AgtxBoard { repo, origin: p.id.clone(), tasks }]) {
            Ok(n) if n > 0 => tracing::info!("доска {}: из agtx перенесено задач: {n}", p.id),
            Ok(_) => {}
            Err(e) => tracing::warn!("доска {}: импорт из agtx: {e:#}", p.id),
        }
    }
    // Прежняя доска agtx по задачам Redmine: по проекту agtx на репозиторий — в доску проекта с Redmine.
    let pid = crate::redmine_board::board_pid(&desk.config()).to_string();
    if pending.contains(&pid) {
        let mut boards = Vec::new();
        for repo in &desk.config().redmine_board.repos {
            if let Ok(Some(tasks)) = reader.tasks(&repo.path).await {
                boards.push(AgtxBoard { repo: Some((repo.name.clone(), repo.path.clone())), origin: crate::redmine_board::project_id(&repo.name), tasks });
            }
        }
        if !boards.is_empty() {
            let _ = import(&desk, &pid, &boards);
        }
    }
}

/// Заметка закрыта (`status:` во frontmatter): такую не переносим.
fn note_closed(status: Option<&str>) -> bool {
    let s = status.unwrap_or_default().trim().to_lowercase();
    ["готов", "сделан", "закрыт", "исправлен", "отмен", "done", "closed"].iter().any(|p| s.starts_with(p))
}

/// Старые задачи проекта — открытые баги реестра (`bugsFile`) и заметки (`notesDir`), не
/// привязанные к задаче доски, issue или PR, — один раз становятся задачами своей доски в
/// Backlog (ничего не запускается; флаг `importedLegacy` в файле доски). Дальше у проекта со
/// своей доской задачи живут только на доске: баги и заметки в списке задач не показываются
/// (`work_tasks::draft_tasks`). Файлы владельца не меняются. Сколько перенесено.
pub fn import_legacy(desk: &Desk, project: &crate::config::WorkProject) -> anyhow::Result<usize> {
    use crate::types::{Stage, WorkSource};
    let pid = project.id.as_str();
    // Нет ни реестра, ни папки заметок — переносить нечего (флаг не ставим: появятся — перенесём).
    if project.redmine || (project.bugs_file.is_none() && project.notes_dir.is_none()) || desk.board.get(pid).imported_legacy {
        return Ok(0);
    }
    // Реестр или папка заметок не найдены (хранилище не смонтировано, путь опечатан) — не переносим
    // и флаг не ставим: иначе пустой список навсегда закрыл бы перенос. Повтор — при следующей загрузке.
    if let Some(f) = project.bugs_file.as_deref().filter(|f| !Path::new(f).is_file()) {
        anyhow::bail!("нет реестра багов {f}, перенос отложен");
    }
    if let Some(d) = project.notes_dir.as_deref() {
        let abs = Path::new(&desk.obsidian.vault_path).join(d);
        if !abs.is_dir() {
            anyhow::bail!("нет папки заметок {}, перенос отложен", abs.display());
        }
    }
    let bugs = match &project.bugs_file {
        Some(f) => crate::bugs::read_bugs(f)?,
        None => vec![],
    };
    let notes = match &project.notes_dir {
        Some(d) => desk.obsidian.list_notes_in(d)?,
        None => vec![],
    };
    // Связи — те же, что у списка задач: заметка задачи доски, issue или PR остаётся при них.
    let ext = crate::work_sync::load_external(&desk.paths.data_dir, pid);
    let src = crate::work_tasks::WorkSources {
        snapshots: Arc::new(Vec::new()),
        agtx: super::engine::board_state(desk, pid).tasks,
        issues: if project.github.is_some() { ext.issues } else { vec![] },
        prs: if project.github.is_some() { ext.prs } else { vec![] },
        bugs,
        notes,
        errors: vec![],
        native: true,
        agtx_refs: desk.board.get(pid).tasks.iter().filter_map(|t| Some((t.id.clone(), t.agtx_ref.clone().filter(|r| !r.is_empty())?))).collect(),
    };
    let bugs_file = project.bugs_file.clone().unwrap_or_default();
    let now = store::now();
    let mut fresh: Vec<Task> = Vec::new();
    for d in crate::work_tasks::link_drafts(&src, crate::util::now_millis()) {
        let note_line = d.note.as_ref().map(|n| format!("Заметка: {}", n.note.abs_path));
        let (title, description, from) = match (d.source, &d.bug, &d.note) {
            (WorkSource::Bug, Some(b), _) => {
                if crate::bugs::bug_stage(&b.status) == Stage::Done {
                    continue;
                }
                let field = |label: &str, v: &str| (!v.is_empty()).then(|| format!("{label}: {v}"));
                let lines = [
                    field("Где", &b.where_),
                    field("Кто нашёл", &b.found_by),
                    field("Статус в реестре", &b.status),
                    field("Коммит", &b.commit),
                    Some(format!("Источник: баг №{} ({}) из реестра {bugs_file}", b.number, b.date)),
                    note_line,
                ];
                let text = lines.into_iter().flatten().collect::<Vec<_>>().join("\n");
                (format!("Баг №{}: {}", b.number, b.title), text, format!("из реестра багов (баг №{})", b.number))
            }
            (WorkSource::Note, _, Some(n)) => {
                if note_closed(n.note.status.as_deref()) {
                    continue;
                }
                let title = if n.note.title.trim().is_empty() { n.note.rel_path.trim_end_matches(".md").to_string() } else { n.note.title.clone() };
                let body = n.body.trim();
                let text = format!("{body}{}Источник: заметка {}", if body.is_empty() { "" } else { "\n\n" }, n.note.abs_path);
                (title, text, format!("из заметки {}", n.note.rel_path))
            }
            _ => continue,
        };
        let sched = super::schedule::TaskSched::initial(None, &title, &description);
        fresh.push(Task {
            id: store::new_id(),
            title,
            description,
            status: "backlog".into(),
            created_at: now.clone(),
            updated_at: now.clone(),
            source: "import".into(),
            sched,
            budget: super::budget::get_cfg(desk, pid).default_task,
            history: vec![HistoryEntry { at: now.clone(), kind: "import".into(), text: from }],
            ..Task::default()
        });
    }
    let n = desk.board.update(pid, |b| {
        if b.imported_legacy {
            return 0;
        }
        let n = fresh.len();
        let mut order = b.tasks.iter().filter(|t| t.priority == store::Priority::default()).map(|t| t.order).max().unwrap_or(0);
        for mut task in fresh {
            order += 10;
            task.order = order;
            task.number = b.next_number();
            b.tasks.push(task);
        }
        b.imported_legacy = true;
        n
    })?;
    if n > 0 {
        tracing::info!("доска {pid}: старые задачи (баги и заметки) перенесены: {n}");
        super::session::changed(desk, pid);
    }
    Ok(n)
}

/// Перенос старых задач по всем проектам со своей доской (при старте).
pub fn import_legacy_all(desk: &Desk) {
    for p in &desk.config().projects {
        if super::native(&desk.config(), &p.id) {
            if let Err(e) = import_legacy(desk, p) {
                tracing::warn!("доска {}: перенос багов и заметок: {e:#}", p.id);
            }
        }
    }
}

/// `agtx` в `~/.local/bin` или в PATH.
fn agtx_program(env: &dyn crate::config::Env) -> Option<PathBuf> {
    let local = env.home().join(".local").join("bin").join("agtx");
    if local.is_file() {
        return Some(local);
    }
    env.var("PATH").unwrap_or_default().split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("agtx")).find(|p| p.is_file())
}

/// Только чтение досок agtx для импорта: `agtx mcp-serve` по stdio, вызовы по очереди.
struct AgtxReader {
    _child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next_id: u64,
    /// (id проекта agtx, папка) из `list_projects`.
    projects: Option<Vec<(String, PathBuf)>>,
}

impl AgtxReader {
    /// `path` — PATH процесса agtx (с `~/.local/bin`: из меню приложение запускается без него).
    async fn start(program: &Path, path: &str) -> anyhow::Result<AgtxReader> {
        let mut child = desk_claude::command::tokio_command(program)
            .arg("mcp-serve")
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| anyhow!("{} mcp-serve: {e}", program.display()))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("нет stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("нет stdout"))?;
        let mut r = AgtxReader { _child: child, stdin, lines: BufReader::new(stdout).lines(), next_id: 1, projects: None };
        r.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "slvs-import", "version": "0.1.0" } })).await?;
        r.write(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await?;
        Ok(r)
    }

    async fn write(&mut self, msg: &Value) -> anyhow::Result<()> {
        let mut line = serde_json::to_vec(msg)?;
        line.push(b'\n');
        self.stdin.write_all(&line).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await?;
        let read = async {
            while let Some(line) = self.lines.next_line().await? {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                if msg.get("id").and_then(Value::as_u64) != Some(id) || msg.get("method").is_some() {
                    continue;
                }
                if let Some(e) = msg.get("error") {
                    bail!("{}", e.get("message").and_then(Value::as_str).unwrap_or("MCP error"));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            bail!("agtx mcp-serve закрыл соединение")
        };
        tokio::time::timeout(Duration::from_secs(30), read).await.map_err(|_| anyhow!("agtx: {method} — нет ответа 30 с"))?
    }

    /// Вызов инструмента; ответ — JSON из текста.
    async fn call(&mut self, name: &str, args: Value) -> anyhow::Result<Value> {
        let r = self.request("tools/call", json!({ "name": name, "arguments": args })).await?;
        let text: Vec<&str> = r
            .get("content")
            .and_then(Value::as_array)
            .map(|c| c.iter().filter(|c| c.get("type").and_then(Value::as_str) == Some("text")).filter_map(|c| c.get("text").and_then(Value::as_str)).collect())
            .unwrap_or_default();
        let text = text.join("\n");
        if r.get("isError").and_then(Value::as_bool) == Some(true) {
            bail!("agtx {name}: {text}");
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// Задачи доски agtx в папке `dir`; `None` — agtx эту папку не знает.
    async fn tasks(&mut self, dir: &str) -> anyhow::Result<Option<Vec<AgtxTask>>> {
        if self.projects.is_none() {
            let list = self.call("list_projects", json!({})).await?;
            let rows = list.as_array().cloned().unwrap_or_default();
            self.projects = Some(
                rows.iter()
                    .filter_map(|p| Some((p.get("id")?.as_str()?.to_string(), crate::config::normalize(Path::new(p.get("path")?.as_str()?)))))
                    .collect(),
            );
        }
        let target = crate::config::normalize(Path::new(dir));
        let Some(pid) = self.projects.as_ref().and_then(|l| l.iter().find(|(_, p)| *p == target).map(|(id, _)| id.clone())) else { return Ok(None) };
        let list = self.call("list_tasks", json!({ "project_id": pid, "include_description": true })).await?;
        let mut out = Vec::new();
        for raw in list.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default() {
            // Ветка, PR и worktree есть только в get_task; у Backlog их нет.
            let detail = if raw.get("status").and_then(Value::as_str) == Some("backlog") {
                None
            } else {
                self.call("get_task", json!({ "project_id": pid, "task_id": raw.get("id") })).await.ok()
            };
            out.push(to_task(&raw, detail.as_ref()));
        }
        Ok(Some(out))
    }
}

/// Задача agtx: поля `get_task` перекрывают поля списка.
pub fn to_task(raw: &Value, detail: Option<&Value>) -> AgtxTask {
    let mut m = raw.as_object().cloned().unwrap_or_default();
    if let Some(d) = detail.and_then(Value::as_object) {
        m.extend(d.clone());
    }
    let s = |k: &str| m.get(k).and_then(Value::as_str).map(String::from);
    AgtxTask {
        id: s("id").unwrap_or_default(),
        title: s("title").unwrap_or_default(),
        description: s("description"),
        status: s("status").unwrap_or_default(),
        phase_status: s("phase_status"),
        blocked_reason: s("blocked_reason"),
        branch: s("branch_name"),
        pr_number: m.get("pr_number").and_then(Value::as_i64),
        pr_url: s("pr_url"),
        worktree_path: s("worktree_path"),
        deps_satisfied: true,
        updated_at: s("updated_at"),
        ..AgtxTask::default()
    }
}

/// Задачи «из agtx» → свои. agtx у проектов со своей доской больше не работает, и такие задачи
/// стояли «только для чтения». Номер agtx остаётся вторичной отметкой (`agtx_ref`), ветка и
/// worktree — те же (агент продолжит в них). Уже влитые (PR влит по локальной копии GitHub или
/// ветка целиком в рабочей ветке) — сразу в Done; начатые — «агент остановлен», «Вернуть в
/// работу» продолжит на своей доске. Сколько перенесено.
pub async fn adopt_agtx(desk: &Desk, pid: &str) -> usize {
    let b = desk.board.get(pid);
    let ext = crate::work_sync::load_external(&desk.paths.data_dir, pid);
    let mut n = 0;
    for t in b.tasks.iter().filter(|t| t.agtx.is_some()) {
        let pr_merged = ext.prs.iter().any(|p| p.state == "MERGED" && (Some(p.number) == t.pr_number || t.branch.as_deref() == Some(p.branch.as_str())));
        let branch_merged = match (&t.repo, &t.branch) {
            (Some(repo), Some(branch)) => {
                let repo = std::path::Path::new(repo);
                let base = match &t.base_branch {
                    Some(b) => Some(b.clone()),
                    None => super::gitops::current_branch(repo).await,
                };
                match base {
                    Some(base) => super::gitops::merged_into(repo, &base, branch).await,
                    None => false,
                }
            }
            _ => false,
        };
        let done = pr_merged || branch_merged || t.status == "done";
        let origin = t.agtx.clone().unwrap_or_default();
        let _ = desk.board.update_task(pid, &t.id, |x| {
            x.agtx_ref = x.agtx_ref.take().or(Some(origin.task_id.clone())).filter(|s| !s.is_empty());
            x.agtx = None;
            if done {
                x.status = "done".into();
                x.phase_status = None;
                x.pending_phase = None;
                x.blocked_reason = None;
            } else if matches!(x.status.as_str(), "planning" | "running" | "review") {
                x.phase_status = Some("exited".into());
                x.blocked_reason = Some("из agtx: агент agtx остановлен — «Вернуть в работу» продолжит здесь".into());
            }
        });
        desk.board.log(pid, &t.id, "import", if done { "из agtx: влита — в Done" } else { "из agtx: теперь своя задача" });
        n += 1;
    }
    if n > 0 {
        tracing::info!("доска {pid}: задачи из agtx стали своими: {n}");
        super::session::changed(desk, pid);
    }
    n
}

/// PR задачи влит (по локальной копии GitHub), а задача ещё не в Done — закрыть её (автопуть:
/// у проектов с git `merge`). Сколько закрыто.
pub async fn close_merged(desk: &std::sync::Arc<Desk>, pid: &str) -> usize {
    let Ok(ctx) = super::engine::ctx(desk, pid) else { return 0 };
    if !super::engine::auto_on(desk, &ctx) {
        return 0;
    }
    let ext = crate::work_sync::load_external(&desk.paths.data_dir, pid);
    let b = desk.board.get(pid);
    let mut n = 0;
    for t in b.tasks.iter().filter(|t| t.status != "done" && t.agtx.is_none() && t.phase_status.as_deref() != Some("working")) {
        let merged = ext.prs.iter().any(|p| p.state == "MERGED" && (Some(p.number) == t.pr_number || (t.branch.as_deref() == Some(p.branch.as_str()) && t.pr_number.is_some())));
        if merged && super::engine::move_task(desk, pid, &t.id, "move_to_done", false).await.is_ok() {
            super::session::curator_note(desk, pid, &t.id, "PR влит на GitHub → в Done (сама)", false).await;
            n += 1;
        }
    }
    n
}
