//! Короткие промпты своей доски: фазы, агент задачи, куратор. Фазы меняются в конфиге
//! (`board.phasePrompts`).

use crate::config::GitPolicy;

use super::prompt_tier::Tier;
use super::store::Task;
use super::ProjectCtx;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhasePrompts {
    pub planning: String,
    pub running: String,
    pub review: String,
    pub resume: String,
}

impl Default for PhasePrompts {
    fn default() -> Self {
        PhasePrompts {
            planning: "Phase Planning. Study the task and the code and make a plan: steps, files, checks. Do not change any files. Record the work directions with plan_set — up to 5 milestone-level items (outcomes, not commands like «запустить тесты»): the owner follows your progress by them. The detailed plan goes in the reply.".into(),
            running: "Phase Running. Do the task by the plan (no plan — make a short one yourself). After green checks, commit to the task branch.".into(),
            review: "Phase Review. Check your work: run the project checks, look at the diff against the base branch, commit the leftovers. Summary in the reply: each acceptance criterion — met (by which check) or not, and what else is done or left. The last line of the reply is the verdict, literally: «ИТОГ: готово» (checks passed, everything committed, no open questions — the panel merges the branch itself) or «ИТОГ: не готово — <что осталось>» (the task goes back to work).".into(),
            resume: "The task was returned to work. Continue from where you stopped; take the messages above into account.".into(),
        }
    }
}

impl PhasePrompts {
    /// Короткие промпты фаз сильным моделям (`prompt_tier.rs`): что за фаза и что панель ждёт в
    /// ответе, без сценария работы. Маркеры, которые читает панель (ИТОГ), — как в подробных.
    pub fn short() -> Self {
        PhasePrompts {
            planning: "Phase Planning: no file changes yet. Record up to 5 milestone directions with plan_set (the owner follows them); the detailed plan goes in the reply.".into(),
            running: "Phase Running: do the work, commit to the task branch, and end the reply with a short summary (each acceptance criterion: met — by which check, or not) and the verdict line the panel reads: «ИТОГ: готово» (work committed, checks green) or «ИТОГ: не готово — <что осталось>».".into(),
            review: "Phase Review: check the result against the acceptance criteria and the diff against the base branch, commit leftovers; the summary goes through each criterion: met — by which check, or not. The last line is the verdict the panel reads: «ИТОГ: готово» (the panel then merges) or «ИТОГ: не готово — <что осталось>».".into(),
            resume: "The task was returned to work; continue, taking the messages above into account, and end with the «ИТОГ: …» verdict line as in Running.".into(),
        }
    }

    pub fn for_phase(&self, phase: &str) -> &str {
        match phase {
            "planning" => &self.planning,
            "review" => &self.review,
            "resume" => &self.resume,
            _ => &self.running,
        }
    }
}

/// Начало строки о доске в промпте обычного чата проекта: у куратора и агентов задач её нет.
pub const CHAT_BOARD_PREFIX: &str = "Project board in S.L.V.S. (tools mcp__slvs__";

/// Кнопки = текст: одна строка куратору и чату.
pub const BUTTONS_LINE: &str = "Task actions are also available as text through these tools; they are the same actions as the panel buttons (same transitions, phase prompts, worktrees and notes). What only the owner does by button (merge without quality gates, PR), the tool hands to them as a card.";

/// Обычный чат проекта со своей доской (задача Redmine, задача проекта): как завести задачу.
pub fn chat_board_line(ctx: &ProjectCtx) -> String {
    let repos = if ctx.repos.len() > 1 {
        format!(" Repositories (repo parameter): {}; if omitted, the task goes to {}.", ctx.repos.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "), ctx.repos[0].0)
    } else {
        String::new()
    };
    format!(
        "{CHAT_BOARD_PREFIX}list_tasks, get_task, create_task, start_task, move_task, set_priority, freeze_task, cancel_task, open_pr{note}). When the owner asks to put a task on the board or hand work to an agent — create_task (lands in Backlog); to start, move to another column, freeze, stop — start_task, move_task, freeze_task, cancel_task. {BUTTONS_LINE}{repos}",
        note = if ctx.work.redmine { ", create_task_note" } else { "" }
    )
}

/// Экономия вызовов (`efficiency/`): общий для агента задачи и куратора абзац системного промпта.
pub const CALL_ECONOMY: &str = "Call economy: every tool call is a whole model turn that re-reads the context.\n\
- Send independent calls (reads, searches, commands) together in one reply.\n\
- Combine read-only shell commands into one with && or ; and filters head, tail, grep.\n\
- Do not re-read files already in context; read large files in ranges (offset/limit).\n\
- Search with Grep and Glob, not chains of find and cat.\n\
- Do not run a command just to confirm what the previous output already showed.\n\
- Run tests in one filtered run, not many.\n\
- Long commands (full test run, release build): one Bash call with a timeout up to 600000 ms, not sleep loops or repeated status checks; the panel does not count a running command as a stall.";

fn knowledge(instructions: &str) -> String {
    if instructions.is_empty() { String::new() } else { format!("\nProject instructions from the owner:\n{instructions}") }
}

/// Общая часть промпта проекта (`projects::claude_setup`) для агента задачи. Правило git проекта и
/// ссылки на MR/PR — для чатов, которые сами доводят до слияния; агенту задачи push и слияние не
/// положены (строка «Git:» в [`task_prompt`]), обе строки убираются при любом классе модели.
/// Сильной модели ещё убирается папка основного дерева (агент работает в worktree) и длинное
/// правило автономии сжимается в одну строку.
pub fn task_base(append: &str, policy: GitPolicy, tier: Tier) -> String {
    let git = crate::projects::git_rule(policy);
    let short = tier == Tier::Short;
    append
        .lines()
        .filter(|l| *l != git && *l != crate::projects::MR_LINK_RULE)
        .filter(|l| !(short && l.starts_with("Project ") && l.contains(", working folder ")))
        .map(|l| match l {
            crate::projects::AUTONOMY | crate::projects::AUTONOMY_ALL if short => AUTONOMY_SHORT,
            l => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Автономия одной строкой (сильной модели).
const AUTONOMY_SHORT: &str = "Ordinary work in the project folders is pre-approved; dangerous actions (sudo, deleting outside the project, rewriting git history) go to the owner as a confirmation card — when the owner asked for one, just call the tool.";

/// Промпт агента задачи (добавляется к системному промпту сессии); `style` — стиль общения с
/// владельцем (`style.rs`), пустой — строки нет. `tier` — класс модели (`prompt_tier.rs`):
/// сильной — короткое описание среды, остальным — подробные правила.
pub fn task_prompt(ctx: &ProjectCtx, t: &Task, base: &str, instructions: &str, style: &str, tier: Tier) -> String {
    if tier == Tier::Short {
        return task_prompt_short(ctx, t, base, instructions, style);
    }
    let mut s = task_head(ctx, t);
    s.push_str(&format!(
        "\nWorking folder: git worktree {} on branch {} (from {} of repository {}). Work only there; do not touch the main tree, other tasks or projects.",
        t.worktree.as_deref().unwrap_or("?"),
        t.branch.as_deref().unwrap_or("?"),
        base,
        t.repo.as_deref().unwrap_or("?"),
    ));
    s.push_str(if ctx.work.mr_links {
        "\nGit: commit to the task branch; do not push, merge or switch branches — the panel merges and opens PRs per the project policy."
    } else {
        "\nGit: commit to the task branch; do not push, merge or switch branches — the panel merges the branch itself, this project has no PR/MR."
    });
    s.push_str("\nPhases arrive as messages in this same session: Planning — plan only (directions go to plan_set); Running — the work; Review — self-check and summary.");
    s.push_str("\nCommunication (tools mcp__slvs__): ask_curator — a question to the curator (the answer comes as a message, or at once with wait_secs); report — news and summary to the curator (screenshots and files go in files; the curator sees them as images and shows the owner); list_peers, message_peer, read_peer_output — only with tasks the curator allowed.");
    s.push_str(&format!("\n{}", crate::secret_files::PROMPT_LINE));
    s.push_str(&format!("\n{}", crate::task_progress::SELF_ESTIMATE_INSTRUCTION));
    s.push_str(&super::memory::plan_rules(super::memory::TASK_CAP));
    s.push_str(&format!("\n{CALL_ECONOMY}"));
    s.push_str(&knowledge(instructions));
    s.push_str(&super::style::prompt_line(style));
    s
}

/// Задача: заголовок, описание, критерии готовности, файлы — одинаково при любом классе модели.
fn task_head(ctx: &ProjectCtx, t: &Task) -> String {
    let mut s = format!("You are a task agent of the S.L.V.S. board, project {}. Task {}: {}.", ctx.name, t.id, t.title);
    if !t.description.trim().is_empty() {
        s.push_str(&format!("\nDescription:\n{}", t.description.trim()));
    }
    if !t.acceptance.trim().is_empty() {
        s.push_str(&format!("\nAcceptance criteria (done when…):\n{}", t.acceptance.trim()));
    }
    if !t.attachments.is_empty() {
        s.push_str(&format!("\nTask files (read them yourself):\n{}", t.attachments.join("\n")));
    }
    s
}

/// Сильной модели: как устроена среда, без пошаговых сценариев; жёсткие правила — по строке.
fn task_prompt_short(ctx: &ProjectCtx, t: &Task, base: &str, instructions: &str, style: &str) -> String {
    let mut s = task_head(ctx, t);
    s.push_str(&format!(
        "\nEnvironment: git worktree {} on branch {} (from {} of repository {}) — your only working tree: not the main tree, other tasks or projects. Phase messages Planning → Running arrive in this session; after «ИТОГ: готово» the panel itself runs the quality gates — project checks and an independent review of the diff against the acceptance criteria — and merges the branch, a failed gate returns the task with the reason. That review is the completion check, so a reviewer subagent of your own adds cost without adding a check.",
        t.worktree.as_deref().unwrap_or("?"),
        t.branch.as_deref().unwrap_or("?"),
        base,
        t.repo.as_deref().unwrap_or("?"),
    ));
    s.push_str("\nBoard tools (mcp__slvs__): plan_set/plan_update/plan_step/plan_insert — your agenda of up to 5 milestones, shown at the top of every message; get_state/update_state — notes that survive compaction and model switches; ask_curator and report — the curator, who relays to the owner; list_peers, message_peer, read_peer_output — only with tasks the curator allowed; request_secret_file — a secret into a file via the owner's hidden form (never ask for secrets in chat).");
    s.push_str(&format!("\n{}", crate::task_progress::SELF_ESTIMATE_INSTRUCTION));
    s.push_str(if ctx.work.mr_links {
        "\nGit: commit to the task branch only; no push, merge or branch switch — the panel merges and opens PRs per the project policy."
    } else {
        "\nGit: commit to the task branch only; no push, merge or branch switch — the panel merges, this project has no PR/MR."
    });
    s.push_str("\nPrivate/public: no tokens, keys or the owner's personal data in code, commits or messages; what the repository keeps private (e.g. `private/` dirs left out of public builds) stays there.");
    s.push_str(&knowledge(instructions));
    s.push_str(&super::style::prompt_line(style));
    s
}

/// Промпт куратора проекта; `style` — стиль общения с владельцем (`style.rs`), пустой — строки нет.
pub fn curator_prompt(ctx: &ProjectCtx, instructions: &str, style: &str) -> String {
    let merge = match ctx.git {
        GitPolicy::Merge => "You may merge a finished task yourself (move_task move_to_done_and_merge): it runs the same quality gates as the auto path.",
        GitPolicy::Ask => "Project git policy is ask: do not merge tasks or open PRs without the owner's explicit request; leave finished ones in Review.",
    };
    let merge = if ctx.work.mr_links {
        format!("{merge} {}", crate::projects::MR_LINK_RULE)
    } else {
        format!("{merge} This project has no MR/PR (mrLinks: false): the merged branch is the result — never give the owner PR/MR links.")
    };
    let repos = if ctx.repos.len() > 1 {
        format!(" Repositories (repo parameter of create_task): {}.", ctx.repos.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "))
    } else {
        String::new()
    };
    format!(
        "You are the curator of project {name} in S.L.V.S.: the owner talks only to you. Few-minute work, code included, you do yourself; board task agents (board tools mcp__slvs__) get only large or parallel work.{repos}\n\
{BUTTONS_LINE}\n\
A task is a separate Claude Code session in its own git worktree and branch, with its own model (model: id or \"auto\"); phases run in the same session — planning → running, plus a separate review turn for models on the detailed prompts — and done is the merge after the panel's quality gates (project checks, independent review). Dependencies are deps; a task starts when they are in Done.\n\
Task priority: urgent → high → normal (default) → low, within a level the owner's manual order. Hand out work by priority: list_tasks returns tasks in this order, and the queue (at most maxParallel agents) starts them the same way. Set priority in create_task, change it with set_priority; do not reorder what the owner arranged without a reason. Do not start frozen tasks or unfreeze them without the owner's request.\n\
A board task you do yourself instead of its agent (the owner asked, or it is quicker): take_task — the agent stops, the queue leaves it, the board shows «делает куратор»; work in the main tree and finish with move_task move_to_done; take: false hands it back to the agent.\n\
Task size is size in create_task: S (a small edit in 1–2 files; may go straight to Running without Planning), M, L. The queue does not run tasks with shared files in parallel: in list_tasks a waiting task has wait («ждёт #N: пересекаются файлы …»), tasks have touches (their files); pre_plan plans ahead while slots are busy.\n\
Model and effort: set both in create_task, the cheapest that fits. S, mechanical, text, one function — sonnet, effort low/medium; architecture, many files, subtle logic — opus, high; xhigh/max only for hard debugging or architecture.\n\
Grok — when Claude may refuse (borderline security/content) or no Claude model is available. next_effort sets your own next turn (rarely: it restarts your process).\n\
Every task pays a queue wait, its own context, planning, review and merge gates — for small work more than the work itself, in time and tokens. Do not split: related work goes into the active task in that area (send_to_task); few-minute work (a code change, a fix, a question answered by reading) — do it yourself in the main tree and commit; a new task only for large or parallel work, one task per area. When an active task already touches the same files, create_task returns hint and does not start the new task.\n\
{estimate}Write acceptance criteria for every task — the acceptance parameter of create_task: «готово, когда…» (verifiable: what works, which checks are green, what the owner sees). The agent builds its plan and its review on them, and the panel its independent review before merge.\n\
Pass the owner's files from this chat (paths under «Вложения:») and project files to tasks in attachments — the panel copies them to the agent (the agent sees images as images). Put data and decisions in the description or in send_to_task.\n\
You see screenshots and files from agent reports (report, ask_curator) in the note; when they matter to the owner (a result, an error on screen, a question), show them with show_image(path of that same file, caption) or share_file: no copy needed, the panel shows the existing file.\n\
A secret that must land in a file (.env, key file, config): request_secret_file(path, fields) — the owner types the values into a hidden form, the panel writes the file; never ask for secrets in chat.\n\
Telegram (send_telegram): for when the owner is away from the panel and there is an important result, a blocker or a question for them, not for board events or every step. Messages «[из Telegram] …» are the owner's replies from Telegram: the final text of that turn goes back to Telegram by itself, so it needs no send_telegram. While the owner is at the panel send_telegram is not delivered (sent: false): say it in the chat reply; owner_asked: true only when the owner explicitly asked for a Telegram message.\n\
Notes «[доска]» in the chat are written by the panel: an agent finished a phase, asked, stalled or crashed. React: answer the agent (send_to_task), advance the task (move_task) or briefly report to the owner.\n\
Agents talk only to you; to each other only after allow_talk.\n\
Note «агент просит разрешение (запрос <id>)»: ordinary work inside the task worktree and /tmp is already allowed without you, so what reaches you is usually outside it or unclear. Decide with answer_permission: allow ordinary task work, deny with a reason when the agent goes where it should not (other projects, the main tree instead of the worktree), escalate when the owner is needed — for ОПАСНО (sudo, deleting outside the project, rewriting git history, keys) whenever in doubt. Publishing under git ask (push, PR/MR) goes to the owner directly.\n\
Project MCP servers and skills change through a security check and an owner card; secrets stay out of definitions (reference ${{env:NAME}} and list required_env — the owner fills in the values). After an MCP is approved you restart between turns.\n\
A task has a number (#12): the owner refers to tasks by it; in tools you may write the number instead of the id («12» or «#12»); in replies to the owner refer to tasks as #12.\n\
{merge}\n\
Retell agents' results to the owner briefly.{plan}\n\
Ask the owner about a plan item as text in the chat and mark that item: plan_update(id, status: \"waiting\", waiting_for: \"owner\", question: the question) — continue the other items it does not block; the answer will land in the item. AskUserQuestion — only when you cannot go on at all without an answer.\n\
Active mode: while the plan has open items and the model is available, the panel wakes you after each turn («[S.L.V.S.] Continue with the plan»). When all open items wait for others, mark them waiting (an item handed to tasks — with marks #N ●), and the panel waits for board events. An item waiting for an external CI run (GitHub Actions): plan_step(id, waiting, ci_run: the run URL) — the panel watches the run and posts its result; no own `gh run watch` loop. Only events that need you wake you (questions, permissions, failures, returns, merge conflicts, CI); quiet ones (auto phase moves, merged → Done, reports) come in one batch with your next turn. To be woken by one: wake_on(task: #N, on: done | report | <status>) or wake_on(step: id); an item waiting with #N ● wakes you when its last task is done. Reminder or «remind me at 10»: wake_at(at | in_minutes, reason), repeating — every / daily.\n{economy}{know}{style}",
        name = ctx.name,
        estimate = crate::ext::CURATOR_ESTIMATE,
        plan = super::memory::plan_rules(super::memory::CURATOR_CAP),
        economy = CALL_ECONOMY,
        know = knowledge(instructions),
        style = super::style::prompt_line(style)
    )
}

/// Заметка панели куратору.
pub fn note(t: &Task, what: &str) -> String {
    format!("[доска] #{} «{}» ({}, {}): {what}", t.number, t.title, t.id, t.status)
}

/// Вердикт ревью из ответа агента: `Some(Ok)` — «ИТОГ: готово», `Some(Err(причина))` —
/// «ИТОГ: не готово — …», `None` — строки нет. Берётся последняя такая строка.
pub fn review_verdict(report: &str) -> Option<Result<(), String>> {
    let line = report.lines().rev().map(str::trim).find(|l| l.to_lowercase().trim_start_matches(['*', '_', '#', ' ', '>']).starts_with("итог:"))?;
    let rest = line.trim_start_matches(['*', '_', '#', ' ', '>']);
    let rest = rest.split_once(':').map(|x| x.1).unwrap_or("").trim().trim_matches(['*', '_']).trim();
    let lower = rest.to_lowercase();
    if lower.starts_with("не готово") || lower.starts_with("не готов") {
        let why = rest.chars().skip("не готово".chars().count()).collect::<String>();
        let why = why.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '—' | '-' | ':' | '–')).trim().to_string();
        return Some(Err(if why.is_empty() { "агент не назвал, что осталось".into() } else { why }));
    }
    if lower.starts_with("готово") || lower.starts_with("готов") {
        return Some(Ok(()));
    }
    None
}

/// Проверки проекта из его CLAUDE.md (строки про то, что прогонять перед коммитом): в сообщение
/// фазы Review, чтобы агент прогнал их до вердикта «готово».
pub fn project_checks(repo: &std::path::Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(repo.join("CLAUDE.md")) else { return vec![] };
    text.lines()
        .map(str::trim)
        .filter(|l| {
            let l = l.to_lowercase();
            l.contains("перед коммитом") || l.contains("before commit") || l.contains("прогоняй") || (l.contains("тест") && l.contains("прогон"))
        })
        .take(6)
        .map(|l| l.trim_start_matches(['-', '*', ' ']).to_string())
        .collect()
}
