//! Запуск сессии агента задачи в её worktree.

use std::sync::Arc;

use anyhow::{anyhow, Context};

use crate::claude_api::{CreateSession, SessionState};
use crate::config::GitPolicy;
use crate::Desk;

use super::super::store::{self, Task};
use super::super::{gitops, prompts, Caller, ProjectCtx, Role};
use super::{adopt_redmine_chats, base_setup, safe, task_key, watch_task};

/// Запустить (или поднять с `--resume`) сессию агента задачи; worktree заводится при первом запуске.
pub async fn start_task_session(desk: &Arc<Desk>, ctx: &ProjectCtx, task: &Task) -> anyhow::Result<SessionState> {
    let board = &desk.board;
    let (repo_name, repo) = match &task.repo {
        Some(r) => ctx.repo(r).cloned().unwrap_or_else(|| (super::super::dir_name(r), r.clone())),
        None => ctx.default_repo().cloned().ok_or_else(|| anyhow!("У проекта нет git-репозитория для задачи"))?,
    };
    let repo_path = std::path::Path::new(&repo);
    let base = match &task.base_branch {
        Some(b) => b.clone(),
        None => gitops::current_branch(repo_path).await.unwrap_or_else(|| "main".into()),
    };
    let name = format!("{}-{}", task.id, store::slug(&task.title));
    let wt_root = gitops::worktrees_dir(&desk.paths.data_dir, &ctx.id, &repo_name);
    // Задача из agtx: её worktree (`.agtx/worktrees/…`) или её ветка — работа продолжается там же.
    let adopted_wt = task.worktree.as_ref().filter(|w| task.agtx_ref.is_some() && std::path::Path::new(w).join(".git").exists());
    let (branch, wt) = match (adopted_wt, &task.branch) {
        (Some(w), Some(b)) => (b.clone(), std::path::PathBuf::from(w)),
        (None, Some(b)) if task.agtx_ref.is_some() && gitops::branch_exists(repo_path, b).await => {
            (b.clone(), gitops::ensure_branch_worktree(repo_path, &wt_root, &name, b).await.context("worktree задачи из agtx")?)
        }
        _ => {
            // Имя ветки — по правилам репозитория (`conventions/`), иначе `task/<id>-<slug>`.
            let br = task.branch.clone().filter(|_| task.worktree.is_some()).or_else(|| super::super::conventions::branch_for(desk, &ctx.id, &repo_name, repo_path, task));
            gitops::ensure_worktree_as(repo_path, &wt_root, &name, br.as_deref(), &base).await.context("worktree задачи")?
        }
    };
    let wt_s = wt.to_string_lossy().into_owned();
    // Правила репозиториев поменялись — куратору (`rules_review.rs`), в фоне.
    super::super::rules_review::spawn_check(desk, &ctx.id, "запуск агента задачи");
    let warm_env = super::super::warm::prepare_worktree(desk, &ctx.id, &task.id, &repo_name, repo_path, &wt).await;
    board.update_task(&ctx.id, &task.id, |t| {
        t.repo = Some(repo.clone());
        t.repo_name = Some(repo_name.clone());
        t.base_branch = Some(base.clone());
        t.branch = Some(branch.clone());
        t.worktree = Some(wt_s.clone());
    })?;
    let task = board.task(&ctx.id, &task.id)?;

    // Модель: своя у задачи, доски или решение маршрутизатора; пока Claude остановлен — запасная.
    let stopped = desk.claude_stop.stopped_until().await.is_some();
    let own = own_model(desk, &ctx.id, &task.id, stopped);
    let mut resolved = crate::task_models::Resolved { model: Some(own.clone()), source: None };
    // «Последняя модель»: продолженный разговор агента остаётся на модели, на которой работал
    // (выбор владельца в чате, переключение), а не на заново вычисленной (маршрутизатор «Авто»
    // решает один раз на задачу, остановка Claude не меняет модель уже идущего агента).
    let last = desk.last_models.for_sdk(task.sdk_session_id.as_deref()).or_else(|| task.launched_model.clone()).filter(|m| !m.is_empty());
    if let Some(m) = last.filter(|_| task.sdk_session_id.is_some() || task.launched_model.is_some()) {
        resolved.model = Some(m);
    }
    // Возвраты с ревью и проверок подряд — перезапуск на другой модели (`quality/`). Модель
    // другого провайдера из запасной цепочки не берётся, пока своя доступна (на Cursor у агента
    // мог не быть шелла и MCP): задача остаётся на своей.
    if let Some(m) = task.retry_model.clone().filter(|m| !m.is_empty()) {
        if task.failover_model.is_none() && super::super::quality::retry_strays(desk, &ctx.id, &m, &own).await {
            board.update_task(&ctx.id, &task.id, |t| t.retry_model = None)?;
            board.log(&ctx.id, &task.id, "retry", &format!("перезапуск на {m} отменён: своя модель {own} доступна, а {m} — другой провайдер"));
            if resolved.model.as_deref() == Some(m.as_str()) {
                resolved.model = Some(own.clone());
            }
        } else {
            resolved.model = Some(m);
        }
    }
    // Своя модель недоступна — агент на запасной из цепочки `task` (`failover.rs`).
    if let Some(m) = task.failover_model.clone().filter(|m| !m.is_empty()) {
        resolved.model = Some(m);
    }
    // Уровень рассуждения задачи (или доски) на эту модель: флаг, вариант модели или «не применяется».
    let effort = super::effort::resolve(desk, task.effort.as_deref(), resolved.model.clone(), task.failover_model.is_none()).await;
    resolved.model = effort.model.clone();

    let token = board.issue_token(Caller { project: ctx.id.clone(), role: Role::Task(task.id.clone()), chat: None });
    let mcp = board.write_mcp_config(&desk.config(), &format!("{}-{}", safe(&ctx.id), task.id), &token)?;
    let mut setup = base_setup(desk, ctx)?;
    let instructions = board.instructions(&ctx.id);
    let (_, style) = super::super::style::get(desk, &ctx.id);
    // Класс модели (`prompt_tier.rs`): сильной — короткое описание среды, остальным — подробные правила.
    let tier = super::super::prompt_tier::for_model(desk, &ctx.id, resolved.model.as_deref());
    setup.append = format!("{}\n{}", prompts::task_base(&setup.append, ctx.git, tier), prompts::task_prompt(ctx, &task, &base, &instructions, &style, tier));
    setup.append.push_str(&super::super::protected::prompt_note(desk, &ctx.id));
    let known = super::super::quality::known_red::list_for(&super::super::quality::QualityConfig::for_project(desk, &ctx.id).known_red, &repo_name);
    if let Some(line) = super::super::quality::known_red::prompt_line(&repo_name, &known) {
        setup.append.push_str(&format!("\n{line}"));
    }
    if super::super::code_graph_desk::start_task(desk, &ctx.id, &task.id, resolved.model.as_deref()) {
        setup.append.push_str(super::super::code_graph_desk::PROMPT_HINT);
    }
    // Задача из Redmine: свежая задача (описание целиком, комментарии) при каждом запуске агента.
    let mut mcp_text = format!("{}\n{}\n{}", task.title, task.description, task.acceptance);
    if let Some(issue) = task.redmine.filter(|_| crate::redmine_brief::enabled(desk, &ctx.id)) {
        let brief = crate::redmine_brief::for_board_task(desk, &ctx.id, &task.id, issue, &task.description).await;
        mcp_text.push_str(&brief);
        setup.append.push_str(&brief);
    }
    // Знания проекта — в конце промпта (не меняются до конца сессии).
    setup.append.push_str(&super::super::brief::block(desk, ctx, true, &mcp_text, tier).await);
    setup.cwd = wt_s.clone();
    let mut extra: Vec<String> = ctx.dirs.iter().filter(|d| **d != wt_s).cloned().collect();
    let files = board.files_dir(&ctx.id);
    if files.exists() {
        extra.push(files.to_string_lossy().into_owned());
    }
    for d in extra {
        if !setup.additional_directories.contains(&d) {
            setup.additional_directories.push(d);
        }
    }
    // Своя ветка в своём worktree: коммит и влить базу в свою ветку (конфликт после ревью) — без
    // вопроса; checkout и вливание в рабочую ветку — только панель. Push: политика проекта `merge` —
    // агент пушит свою ветку (запрет в `disallowedTools` сильнее любого одобрения, поэтому общий
    // `git push*` там не держим); `ask` — только владелец. Force-push запрещён базой (`GIT_FORBIDDEN`).
    setup.allowed_tools.extend(
        ["Bash(git add *)", "Bash(git commit *)", "Bash(git status*)", "Bash(git diff*)", "Bash(git log*)", "Bash(git merge *)", "Bash(git show*)", "Bash(gh pr view*)"]
            .map(String::from),
    );
    setup.allowed_tools.retain(|t| !matches!(t.as_str(), "Bash(git push *)" | "Bash(gh pr create*)" | "Bash(gh pr merge*)" | "Bash(git checkout *)" | "Bash(git switch *)"));
    setup.disallowed_tools.extend(["Bash(git checkout*)", "Bash(git switch*)"].map(String::from));
    setup.disallowed_tools.extend(push_denied(ctx.git, &base));
    if desk.config().board.autonomy || ctx.autonomy {
        // Пишет агент в своём worktree, файлах проекта, вложениях и папках из прогрева (`warm/`)
        // (`CARGO_TARGET_DIR`); основное дерево репозиториев — только читать (запись спросит куратора).
        let repos: Vec<&String> = ctx.repos.iter().map(|(_, p)| p).collect();
        let mut roots = vec![wt_s.clone()];
        roots.extend(setup.additional_directories.iter().filter(|d| !repos.contains(d)).cloned());
        roots.extend(warm_env.iter().map(|(_, v)| v.clone()).filter(|v| v.starts_with('/')));
        setup.trusted_roots = roots;
        setup.read_only_roots = repos.into_iter().cloned().collect();
        // Публикует панель (push, PR/MR): у агента `git push`, `gh pr create|merge`, `glab mr create|merge`
        // — вопрос куратору при любой политике git, push в main/master — владельцу (`autonomy::Trusted`).
        setup.git_merge = Some(false);
    }
    setup.env.extend(warm_env);
    setup.mcp_configs.push(mcp);
    // MCP только нужные задаче (`mcp_pick.rs`, настройка проекта `mcpPerTask`).
    super::super::mcp_pick::apply_task(desk, &ctx.id, &task, &mcp_text, &mut setup);
    setup.effort = effort.flag.clone();
    super::super::context::apply(desk, &mut setup, resolved.model.as_deref());
    super::super::efficiency::apply_prompt(desk, &ctx.id, &mut setup, resolved.model.as_deref());
    super::super::limits::apply(desk, &ctx.id, &task.id, &mut setup);

    let backend = desk.claude();
    // Разговор шёл на модели другого провайдера (Cursor, BotHub, подписка Claude): другой бэкенд,
    // окружение и набор инструментов — `--resume` тянул бы чужой разговор (на Cursor — без шелла).
    // Новый разговор с передачей дел, прежний — «Предыдущая часть»; тот же провайдер — `--resume`.
    let conv_model = task.sdk_model.clone().or_else(|| desk.last_models.for_sdk(task.sdk_session_id.as_deref())).or_else(|| task.launched_model.clone()).filter(|m| !m.is_empty());
    let provider_switch = task
        .sdk_session_id
        .clone()
        .zip(conv_model.filter(|c| crate::provider_health::route_key(Some(c)) != crate::provider_health::route_key(resolved.model.as_deref())));
    let resume = task.sdk_session_id.clone().filter(|_| provider_switch.is_none());
    // Номер Redmine могли привязать уже после заведения — прежние чаты по нему в ленту агента.
    adopt_redmine_chats(desk, &ctx.id, &task.id);
    let history = super::super::context::history_with_parts(desk, &ctx.id, &super::super::memory::Agent::Task(task.id.clone()), task.sdk_session_id.as_deref(), &wt_s).await;
    let launch = crate::app::launch(desk, &ctx.id).map_err(|e| anyhow!("{}", e.message()))?;
    let state = backend
        .create_session(CreateSession {
            project_id: ctx.id.clone(),
            task_key: Some(task_key(&task.id)),
            coordinator: false,
            title: format!("Задача · {}", task.title),
            resume,
            permission_mode: None,
            model: resolved.model.clone(),
            history,
            setup,
            launch,
        })
        .await
        .map_err(|e| anyhow!("{e}"))?;
    let agent = super::super::memory::Agent::Task(task.id.clone());
    if let Some((prev, _)) = &provider_switch {
        backend.set_rolled_from(&state.id, prev);
    }
    let rolled = state.rolled_from.clone().or_else(|| provider_switch.as_ref().map(|(p, _)| p.clone()));
    if let Some(prev) = &rolled {
        // Разговор слишком большой для провайдера (`desk_claude::oversize`) или провайдер сменился —
        // новый, прежний — «предыдущая часть».
        desk.board.memory.update(&ctx.id, &agent, |m| {
            if !m.parts.contains(prev) {
                m.parts.push(prev.clone());
            }
        });
        super::super::memory::attach_turns(desk, &ctx.id, &agent, prev, &state.cwd).await;
    }
    board.update_task(&ctx.id, &task.id, |t| {
        t.session_id = Some(state.id.clone());
        if state.sdk_session_id.is_some() {
            t.sdk_session_id = state.sdk_session_id.clone();
        }
        if let Some(prev) = &rolled {
            t.sdk_session_id = state.sdk_session_id.clone().filter(|s| s != prev);
        }
        t.launched_model = Some(resolved.model.clone().unwrap_or_default());
        t.sdk_model = resolved.model.clone();
        t.launched_effort = effort.explicit.map(String::from);
        t.effort_note = Some(effort.note.clone());
    })?;
    desk.last_models.record(state.sdk_session_id.as_deref(), &ctx.id, "task", resolved.model.as_deref(), "start");
    board.log(&ctx.id, &task.id, "session", &format!("сессия {} на {}", state.id, resolved.model.as_deref().unwrap_or("модели по умолчанию")));
    // Перезапуск или новый разговор агента — передача дел с первым сообщением (не в самом первом запуске).
    if let Some((prev, from)) = &provider_switch {
        let to = resolved.model.as_deref().unwrap_or("?");
        board.log(&ctx.id, &task.id, "session", &format!("другой провайдер ({from} → {to}): новый разговор агента, прежний {prev} — «Предыдущая часть»"));
        super::super::memory::mark_handoff(desk, &ctx.id, &agent, &format!("модель сменилась на другого провайдера ({from} → {to}): разговор начат заново, прежняя часть — «Предыдущая часть»"));
    } else if state.rolled_from.is_some() {
        super::super::memory::mark_handoff(desk, &ctx.id, &agent, "разговор начат заново: прежний слишком большой для запроса провайдера (прежняя часть — «Предыдущая часть»)");
    } else if task.sdk_session_id.is_some() {
        super::super::memory::mark_handoff(desk, &ctx.id, &agent, "агент перезапущен (разговор продолжен с --resume; мог быть сжат или дойти не целиком)");
    } else if desk.board.memory.get(&ctx.id, &agent).turns_digest.is_some() {
        // Причину (очистка истории, окно модели) отметил тот, кто начал новый разговор; ходы — в выжимке.
    } else if desk.board.memory.get(&ctx.id, &agent).plan.steps.iter().any(|s| s.status == "done") || task.last_report.is_some() {
        super::super::memory::mark_handoff(desk, &ctx.id, &agent, "новый разговор агента: прежней истории в нём нет");
    }
    watch_task(desk, &ctx.id, &task.id, &state.id);
    Ok(state)
}

/// Своя модель задачи: выбор задачи или доски, маршрутизатор — только при явном «Авто» у задачи;
/// без выбора — модель доски по умолчанию (Opus: CLI без --model через CLIProxy брал Sonnet).
/// Пока Claude остановлен (`stopped`) — запасная из настроек моделей.
pub fn own_model(desk: &Desk, pid: &str, task_id: &str, stopped: bool) -> String {
    let p = desk.task_models.project(pid);
    let global = desk.task_models.global_fallback.clone();
    let resolved = crate::task_models::resolve(&p, Some(task_id), stopped, global.as_deref(), desk.task_models.router_on);
    let explicit_auto = p.tasks.get(task_id).map(String::as_str) == Some(crate::task_models::AUTO);
    let routed = resolved.source == Some(crate::task_models::Source::Router) && !explicit_auto;
    resolved.model.filter(|m| !routed && !m.is_empty()).unwrap_or_else(|| desk.config().board.default_model.clone())
}

/// Запреты push для агента задачи. `ask` — любой push (решает владелец). `merge` — только в рабочую
/// ветку (`base`), `main` и `master`: свою ветку агент пушит сам, влитие в базу делает панель.
fn push_denied(policy: GitPolicy, base: &str) -> Vec<String> {
    if policy == GitPolicy::Ask {
        return vec!["Bash(git push*)".into()];
    }
    let mut branches = vec!["main", "master"];
    if !branches.contains(&base) {
        branches.push(base);
    }
    branches.iter().flat_map(|b| [format!("Bash(git push * {b})"), format!("Bash(git push *:{b})"), format!("Bash(git push * +{b})")]).collect()
}


#[cfg(test)]
mod push_denied_tests {
    use super::push_denied;
    use crate::config::GitPolicy;

    #[test]
    fn ask_denies_any_push() {
        assert_eq!(push_denied(GitPolicy::Ask, "main"), vec!["Bash(git push*)"]);
    }

    #[test]
    fn merge_allows_own_branch_but_not_base_main_master() {
        let d = push_denied(GitPolicy::Merge, "claude/desk-rust");
        assert!(!d.iter().any(|t| t == "Bash(git push*)"), "{d:?}");
        for b in ["main", "master", "claude/desk-rust"] {
            for t in [format!("Bash(git push * {b})"), format!("Bash(git push *:{b})"), format!("Bash(git push * +{b})")] {
                assert!(d.contains(&t), "{t} в {d:?}");
            }
        }
        // База main не дублируется.
        assert_eq!(push_denied(GitPolicy::Merge, "main").len(), 6);
    }
}
