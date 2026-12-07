//! Сессия куратора проекта: подъём, перезапуск, смена разговора, чаты для панели.

use std::sync::Arc;

use anyhow::anyhow;

use crate::claude_api::{CreateSession, SessionState, SessionStatus};
use crate::config::GitPolicy;
use crate::Desk;

use super::super::{prompts, Caller, Role};
use super::curator_watch::watch_curator;
use super::{alive, base_setup, changed, safe, task_of_key};

/// Куратор проекта: живая сессия, иначе продолжение последней (`--resume`), иначе новая.
/// Куратор по запросу из панели (выбор чата, «Цель для доски»): модель из выбора владельца берётся
/// только для нового разговора; продолженный куратор остаётся на своей последней модели.
pub async fn ensure_curator_ui(desk: &Arc<Desk>, pid: &str, model: Option<String>) -> anyhow::Result<SessionState> {
    let has_conversation = desk.board.get(pid).curator.sdk_session_id.is_some();
    ensure_curator(desk, pid, if has_conversation { None } else { model }).await
}

pub async fn ensure_curator(desk: &Arc<Desk>, pid: &str, model: Option<String>) -> anyhow::Result<SessionState> {
    let ctx = super::super::project_ctx(&desk.config(), pid).ok_or_else(|| anyhow!("У проекта нет доски"))?;
    let _g = desk.board.lock_for(&format!("{pid}#curator")).await;
    adopt_stored_curator(desk, pid);
    let cur = desk.board.get(pid).curator.clone();
    if let Some(s) = alive(desk, cur.session_id.as_deref()) {
        return Ok(s);
    }
    let previous = cur.session_id.clone().or_else(|| last_closed(pid));
    super::super::rules_review::spawn_check(desk, pid, "запуск куратора");
    let token = desk.board.issue_token(Caller { project: pid.to_string(), role: Role::Curator, chat: None });
    let mcp = desk.board.write_mcp_config(&desk.config(), &format!("{}-curator", safe(pid)), &token)?;
    let mut setup = base_setup(desk, &ctx)?;
    let files = desk.board.files_dir(pid);
    std::fs::create_dir_all(&files).ok();
    setup.additional_directories.push(files.to_string_lossy().into_owned());
    let (style, _) = super::super::style::get(desk, pid);
    // С компаньоном стиль владельца — голос аватара (`[say: …]`), а чат куратора деловой.
    let chat_style = if crate::companion::enabled(&desk.paths.data_dir) { "" } else { style.as_str() };
    setup.append = format!(
        "{}\n{}{}{}",
        setup.append,
        prompts::curator_prompt(&ctx, &desk.board.instructions(pid), chat_style),
        crate::companion::prompt_block(&desk.paths.data_dir, &style),
        super::super::brief::block(desk, &ctx, false, &super::super::brief::curator_query(desk, pid)).await
    );
    // «Взять в работу» задачу Redmine — куратору тот же процесс, что чату (агентам задач — нет).
    if ctx.work.redmine {
        setup.append = format!("{}\n{}", setup.append, crate::projects::INTAKE);
    }
    setup.allowed_tools.extend(["Read", "Grep", "Glob", "Bash(git *)"].map(String::from));
    if ctx.git == GitPolicy::Ask {
        setup.allowed_tools.retain(|t| t != "Bash(git *)");
        setup.allowed_tools.extend(["Bash(git status*)", "Bash(git log*)", "Bash(git diff*)", "Bash(git show*)"].map(String::from));
    }
    setup.mcp_configs.push(mcp);
    setup.effort = Some(desk.config().board.effort.clone());
    if setup.trusted_roots.is_empty() && desk.config().board.autonomy {
        let mut roots = ctx.dirs.clone();
        roots.extend(setup.additional_directories.iter().cloned());
        setup.trusted_roots = roots;
    }
    let backend = desk.claude();
    let resume = cur.sdk_session_id.clone();
    let history = super::super::context::history_with_parts(desk, pid, &super::super::memory::Agent::Curator, resume.as_deref(), &setup.cwd).await;
    let launch = crate::app::launch(desk, pid).map_err(|e| anyhow!("{}", e.message()))?;
    // Явная модель (владелец, переключение) — она; иначе последняя модель разговора, потом
    // последняя модель куратора проекта, и только без них — модель доски по умолчанию.
    let explicit = model.filter(|m| !m.trim().is_empty());
    let by = if explicit.is_some() { "start" } else { "restart" };
    let model = explicit
        .or_else(|| desk.last_models.for_sdk(resume.as_deref()))
        .or(cur.model.clone())
        .or_else(|| desk.last_models.for_scope(pid, "curator"))
        .or_else(|| Some(desk.config().board.default_model.clone()));
    super::super::context::apply(desk, &mut setup, model.as_deref());
    super::super::efficiency::apply_prompt(desk, pid, &mut setup, model.as_deref());
    let restarted = resume.is_some();
    let state = backend
        .create_session(CreateSession {
            project_id: pid.to_string(),
            task_key: None,
            coordinator: true,
            title: format!("Куратор · {}", ctx.name),
            resume,
            permission_mode: None,
            model: model.clone(),
            history,
            setup,
            launch,
        })
        .await
        .map_err(|e| anyhow!("{e}"))?;
    desk.last_models.record(state.sdk_session_id.as_deref(), pid, "curator", model.as_deref(), by);
    desk.board.update(pid, |b| {
        b.curator.session_id = Some(state.id.clone());
        b.curator.model = model;
        if state.sdk_session_id.is_some() {
            b.curator.sdk_session_id = state.sdk_session_id.clone();
        }
        // Разговор слишком большой для провайдера — начат новый (`desk_claude::oversize`): прежний —
        // «предыдущая часть разговора».
        if state.rolled_from.is_some() {
            b.curator.sdk_session_id = None;
        }
    })?;
    if let Some(prev) = &state.rolled_from {
        desk.board.memory.update(pid, &super::super::memory::Agent::Curator, |m| {
            if !m.parts.contains(prev) {
                m.parts.push(prev.clone());
            }
        });
        super::super::memory::attach_turns(desk, pid, &super::super::memory::Agent::Curator, prev, &state.cwd).await;
    }
    // Новый процесс CLI — разрыв: первый ход начнётся с передачи дел (план, записи, доска).
    let why = if state.rolled_from.is_some() {
        "разговор начат заново: прежний слишком большой для запроса провайдера (прежняя часть — «Предыдущая часть»)"
    } else if restarted {
        "куратор перезапущен (разговор продолжен с --resume; мог быть сжат или дойти не целиком)"
    } else if desk.board.memory.get(pid, &super::super::memory::Agent::Curator).turns_digest.is_some() {
        "разговор начат заново (владелец очистил историю или окно модели меньше прежнего разговора): последние ходы прежнего — ниже"
    } else {
        "новый разговор: прежней истории в нём нет"
    };
    super::super::memory::mark_handoff(desk, pid, &super::super::memory::Agent::Curator, why);
    watch_curator(desk, pid, &state.id);
    if let Some(p) = &previous {
        remember_closed(p, pid);
    }
    // Чат куратора в панели (и на телефоне) переходит на новую сессию сам: прежняя лента остаётся
    // видна до перехода, а ответ на сообщение владельца — уже в новой.
    desk.bus.emit(crate::types::DeskEvent::CuratorSession { project: pid.to_string(), session_id: state.id.clone(), previous });
    changed(desk, pid);
    Ok(state)
}

/// Закрытые сессии куратора: id → проект. Менеджер сессий забывает закрытую сессию, а панель
/// ещё показывает её ленту: сообщение владельца туда должно дойти до живого куратора проекта.
fn closed_curators() -> &'static std::sync::Mutex<Vec<(String, String)>> {
    static C: std::sync::OnceLock<std::sync::Mutex<Vec<(String, String)>>> = std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

pub(crate) fn remember_closed(sid: &str, pid: &str) {
    let mut c = closed_curators().lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|(s, _)| s != sid);
    c.push((sid.to_string(), pid.to_string()));
    let n = c.len();
    if n > 200 {
        c.drain(..n - 200);
    }
}

/// Последняя закрытая сессия куратора проекта.
fn last_closed(pid: &str) -> Option<String> {
    closed_curators().lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find(|(_, p)| p == pid).map(|(s, _)| s.clone())
}

/// Проект, чьим куратором была сессия `sid` (живая, закрытая или уже забытая менеджером).
fn curator_project(desk: &Desk, sid: &str, state: Option<&SessionState>) -> Option<String> {
    if let Some(s) = state {
        return (super::super::memory::Agent::of(desk, s) == Some(super::super::memory::Agent::Curator)).then(|| s.project_id.clone());
    }
    if let Some((_, pid)) = closed_curators().lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(s, _)| s == sid) {
        return Some(pid.clone());
    }
    desk.config().project_ids().into_iter().find(|pid| super::super::native(&desk.config(), pid) && desk.board.get(pid).curator.session_id.as_deref() == Some(sid))
}

/// Сообщение владельца в чат куратора, чья сессия закрыта (процесс CLI вышел или упал, сессию
/// закрыли перезапуском, новой частью разговора, простоем): поднять куратора проекта — живого,
/// продолженного с `--resume` или нового с передачей дел — и вернуть его сессию. `None` — сессия
/// жива или это не куратор: отправлять как обычно.
pub async fn revive_curator(desk: &Arc<Desk>, sid: &str, state: Option<&SessionState>) -> Option<anyhow::Result<SessionState>> {
    if state.is_some_and(|s| !matches!(s.status, SessionStatus::Closed | SessionStatus::Error)) {
        return None;
    }
    let pid = curator_project(desk, sid, state)?;
    remember_closed(sid, &pid);
    tracing::info!("доска {pid}: сообщение владельца в закрытый чат куратора {sid} — поднимаю куратора");
    Some(ensure_curator(desk, &pid, None).await)
}

/// Чат куратора среди сохранённых: из дублей прежних версий берётся самый свежий; остальные —
/// обычные старые чаты проекта (их видно и можно удалить в «Чатах проекта»).
/// `retired` — прежние разговоры куратора после «Очистить историю»: их не подхватывать.
pub fn pick_curator(stored: &[crate::claude_api::StoredSession], pid: &str, retired: &[String]) -> Option<crate::claude_api::StoredSession> {
    stored
        .iter()
        .filter(|s| s.project_id == pid && s.task_key.is_none() && s.coordinator == Some(true) && s.title.starts_with("Куратор"))
        .filter(|s| !retired.contains(&s.sdk_session_id))
        .max_by(|a, b| a.last_active_at.cmp(&b.last_active_at))
        .cloned()
}

/// У доски нет id разговора куратора (файл доски новее или потерян) — взять его из сохранённых.
pub fn adopt_stored_curator(desk: &Desk, pid: &str) {
    let cur = desk.board.get(pid).curator.clone();
    if cur.sdk_session_id.is_some() || cur.session_id.is_some() {
        return;
    }
    if let Some(s) = pick_curator(&desk.claude().all_stored_sessions(), pid, &cur.retired) {
        tracing::info!("доска {pid}: куратор — сохранённый чат {}", s.sdk_session_id);
        let _ = desk.board.update(pid, |b| {
            if b.curator.sdk_session_id.is_none() {
                b.curator.sdk_session_id = Some(s.sdk_session_id.clone());
            }
        });
    }
}

/// Закрыть живую сессию куратора и освободить его место: следующий `ensure_curator` начнёт
/// `sdk` (или новый разговор, если `None`). Прежний разговор — обычный старый чат; он и возвращается.
pub(crate) async fn release_curator(desk: &Arc<Desk>, pid: &str, next: Option<String>) -> anyhow::Result<Option<String>> {
    let _g = desk.board.lock_for(&format!("{pid}#curator")).await;
    let cur = desk.board.get(pid).curator.clone();
    let live = alive(desk, cur.session_id.as_deref());
    let old = live.as_ref().and_then(|s| s.sdk_session_id.clone()).or(cur.sdk_session_id.clone());
    if let Some(s) = live {
        let _ = desk.claude().interrupt(&s.id).await;
        desk.claude().close_session(&s.id).await;
        remember_closed(&s.id, pid);
    }
    desk.board.update(pid, |b| {
        b.curator.session_id = None;
        if let Some(o) = old.as_ref().filter(|o| next.as_ref() != Some(*o)) {
            if !b.curator.retired.contains(o) {
                b.curator.retired.push(o.clone());
            }
        }
        if let Some(n) = &next {
            b.curator.retired.retain(|r| r != n);
        }
        b.curator.sdk_session_id = next;
    })?;
    Ok(old)
}

/// «Очистить историю» куратора: прежний разговор уходит в старые чаты, куратор начинает новый
/// (знания проекта и доска остаются). Возвращает новую сессию и id прежнего разговора.
/// `keep_turns` — передать новому разговору выжимку прежнего (владелец не просил удалить его совсем).
pub async fn reset_curator(desk: &Arc<Desk>, pid: &str, model: Option<String>, keep_turns: bool) -> anyhow::Result<(SessionState, Option<String>)> {
    super::super::project_ctx(&desk.config(), pid).ok_or_else(|| anyhow!("У проекта нет доски"))?;
    adopt_stored_curator(desk, pid);
    super::super::memory::checkpoint_before(desk, pid, &super::super::memory::Agent::Curator, "перед «Очистить историю»").await;
    let old = release_curator(desk, pid, None).await?;
    if let Some(o) = old.as_deref().filter(|_| keep_turns) {
        super::super::memory::attach_turns(desk, pid, &super::super::memory::Agent::Curator, o, "").await;
    }
    let s = ensure_curator(desk, pid, model).await?;
    tracing::info!("доска {pid}: история куратора очищена, прежний разговор {old:?} — в старых чатах");
    Ok((s, old))
}

/// «Сделать куратором» старый чат проекта: живой куратор закрывается, его разговор — в старые чаты.
pub async fn adopt_curator(desk: &Arc<Desk>, pid: &str, sdk: &str) -> anyhow::Result<(SessionState, Option<String>)> {
    super::super::project_ctx(&desk.config(), pid).ok_or_else(|| anyhow!("У проекта нет доски"))?;
    let stored = desk.claude().find_stored_session(sdk).ok_or_else(|| anyhow!("Такого чата нет в списке"))?;
    if stored.project_id != pid {
        anyhow::bail!("Чат другого проекта");
    }
    if task_of_key(stored.task_key.as_deref()).is_some() {
        anyhow::bail!("Это чат задачи доски: куратором его не сделать");
    }
    let old = release_curator(desk, pid, Some(sdk.to_string())).await?;
    let s = ensure_curator(desk, pid, None).await?;
    Ok((s, old.filter(|o| o != sdk)))
}

/// Чаты проекта со своей доской для панели: куратор (один на проект) и чаты задач.
pub fn chat_slots(desk: &Desk, pid: &str) -> serde_json::Value {
    adopt_stored_curator(desk, pid);
    let b = desk.board.get(pid);
    let cur = &b.curator;
    let live = alive(desk, cur.session_id.as_deref());
    let tasks: Vec<serde_json::Value> = b
        .sorted()
        .into_iter()
        .filter(|t| t.agtx.is_none() && (t.session_id.is_some() || t.sdk_session_id.is_some()))
        .map(|t| {
            let s = alive(desk, t.session_id.as_deref());
            serde_json::json!({
                "id": t.id,
                "number": t.number,
                "title": t.title,
                "status": t.status,
                "phaseStatus": t.phase_status,
                "sessionId": s.as_ref().map(|s| s.id.clone()),
                "sdkSessionId": t.sdk_session_id,
                "working": t.phase_status.as_deref() == Some("working"),
            })
        })
        .collect();
    serde_json::json!({
        "curator": {
            "sessionId": live.as_ref().map(|s| s.id.clone()),
            "sdkSessionId": live.as_ref().and_then(|s| s.sdk_session_id.clone()).or(cur.sdk_session_id.clone()),
            "model": cur.model,
            "inbox": cur.inbox.len(),
        },
        "tasks": tasks,
    })
}

/// Перезапустить куратора с тем же разговором (`--resume` и правильная настройка: MCP доски,
/// инструменты). Нужна, когда инструменты доски пропали.
pub async fn restart_curator(desk: &Arc<Desk>, pid: &str, why: &str) -> anyhow::Result<SessionState> {
    let cur = desk.board.get(pid).curator.clone();
    let live = alive(desk, cur.session_id.as_deref());
    let sdk = live.as_ref().and_then(|s| s.sdk_session_id.clone()).or(cur.sdk_session_id.clone());
    release_curator(desk, pid, sdk).await?;
    let s = ensure_curator(desk, pid, None).await?;
    let _ = desk.claude().post_notice(&s.id, &format!("S.L.V.S.: куратор перезапущен с тем же разговором ({why}) — инструменты доски на месте.")).await;
    tracing::warn!("доска {pid}: куратор перезапущен: {why}");
    Ok(s)
}

