//! Ворота качества переживают перезапуск панели. Пока идут ворота (`quality/`), у задачи в файле
//! доски лежит [`GateState`]: этап (`presync`, `checks`, `review`, `merge`), номер попытки, когда
//! начата, группы процессов проверок и сессия ревьюера. После перезапуска ([`on_restart`], из
//! `engine::recover`): живые группы процессов проверок гасятся, недоделанное слияние (`MERGE_HEAD`
//! от ветки задачи — в worktree после presync или в основном дереве при слиянии) отменяется, задача
//! ждёт продолжения. Продолжение ([`resume`], из `resume.rs`): осиротевшая сессия ревьюера
//! закрывается и убирается из списка чатов, ворота идут заново с начала; если слияние успело
//! дойти до конца — задача просто закрывается.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::claude_api::TaskFilter;
use crate::Desk;

use super::store::{self, Task};
use super::{engine, gitops, quality, session};

/// Начало причины у задачи, чьи ворота прервал перезапуск панели.
pub const RESTART_REASON: &str = "панель перезапущена во время проверок перед слиянием";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GateState {
    /// `presync` | `checks` | `review` | `merge`.
    pub stage: String,
    /// Номер прогона ворот у задачи (растёт с каждым запуском).
    pub attempt: u32,
    pub started_at: String,
    /// Группы процессов идущих проверок (`kill -- -<pgid>`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pgids: Vec<i32>,
    /// Сессия ревьюера панели (id), пока идёт ревью.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_session: Option<String>,
    /// Этап, на котором ворота прервал перезапуск: задача ждёт [`resume`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<String>,
}

fn update(desk: &Desk, pid: &str, id: &str, f: impl FnOnce(&mut GateState)) {
    let _ = desk.board.update_task(pid, id, |t| {
        let mut g = t.gate.clone().unwrap_or_default();
        f(&mut g);
        t.gate = Some(g);
    });
}

/// Ворота начались: новая попытка с этапа `stage`. Возвращает её номер — по нему прогон потом
/// узнаёт, что его вытеснил более новый ([`current`]). Группы проверок прежнего прогона, если он
/// ещё идёт, остаются в списке: их можно погасить ([`stop_checks`]).
pub fn begin(desk: &Desk, pid: &str, id: &str, stage: &str) -> u32 {
    let mut attempt = 0;
    update(desk, pid, id, |g| {
        attempt = g.attempt + 1;
        *g = GateState { stage: stage.into(), attempt, started_at: store::now(), pgids: std::mem::take(&mut g.pgids), ..GateState::default() };
    });
    attempt
}

/// Прогон ворот `attempt` ещё действующий: задача не в Done, ворота не сняты и не начаты заново.
/// `Err` — почему его результат уже не применяется.
pub fn current(t: &Task, attempt: u32) -> Result<(), String> {
    if t.status == "done" {
        return Err("задача уже в Done".into());
    }
    match &t.gate {
        None => Err("ворота задачи уже закрыты".into()),
        Some(g) if g.attempt != attempt => Err(format!("начат более новый прогон ворот (попытка {})", g.attempt)),
        Some(_) => Ok(()),
    }
}

/// Задача закрывается (перед удалением её worktree): ворота снимаются — итог любого ещё идущего
/// прогона после этого устаревший ([`current`]), — и только потом гасятся его проверки, чтобы их
/// провал не успел вернуть задачу. Возвращает, сколько проверок было живо. Без `/proc` (не Linux)
/// группы не гасятся — тогда запоздалый итог отсекает [`current`].
pub fn stop_checks(desk: &Desk, pid: &str, id: &str) -> usize {
    let mut pgids = Vec::new();
    let _ = desk.board.update_task(pid, id, |t| {
        if let Some(g) = t.gate.take() {
            pgids = g.pgids;
        }
    });
    pgids.iter().filter(|p| kill_group(**p)).count()
}

pub fn stage(desk: &Desk, pid: &str, id: &str, stage: &str) {
    update(desk, pid, id, |g| g.stage = stage.into());
}

/// Проверка запущена своей группой процессов / закончилась. Ворота уже сняты (задачу влили, пока
/// проверка шла) — состояние не заводится заново: иначе у задачи в Done повиснут «ворота».
pub fn track_pgid(desk: &Desk, pid: &str, id: &str, pgid: i32, on: bool) {
    let _ = desk.board.update_task(pid, id, |t| {
        if let Some(g) = t.gate.as_mut() {
            g.pgids.retain(|p| *p != pgid);
            if on {
                g.pgids.push(pgid);
            }
        }
    });
}

pub fn review_session(desk: &Desk, pid: &str, id: &str, sid: Option<String>) {
    update(desk, pid, id, |g| g.review_session = sid);
}

/// Ворота закончились (вердикт, слияние или его ошибка): состояния больше нет.
pub fn clear(desk: &Desk, pid: &str, id: &str) {
    let _ = desk.board.update_task(pid, id, |t| t.gate = None);
}

// ---------- после перезапуска ----------

/// Переменная окружения, которой помечен лидер группы процессов проверки (`quality::run_check_tracked`).
pub const CHECK_MARK: &str = "SLVS_GATE_CHECK";

/// Своя группа процессов (поле 5 `/proc/self/stat`).
fn own_pgrp() -> Option<i32> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// Группу можно гасить только если её лидер жив, сам ведёт группу, помечен [`CHECK_MARK`] и это не наша
/// группа. Номер из файла доски после перезапуска мог достаться чужому процессу: без этих проверок
/// `kill -KILL -- -pgid` однажды убил все процессы контейнера.
fn is_our_check_group(pgid: i32) -> bool {
    if pgid <= 1 || own_pgrp() == Some(pgid) {
        return false;
    }
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pgid}/stat")) else { return false };
    let Some(rest) = stat.rfind(')').map(|i| &stat[i + 2..]) else { return false };
    if rest.split_whitespace().nth(2).and_then(|g| g.parse::<i32>().ok()) != Some(pgid) {
        return false;
    }
    let Ok(env) = std::fs::read(format!("/proc/{pgid}/environ")) else { return false };
    let mark = format!("{CHECK_MARK}=1");
    env.split(|b| *b == 0).any(|kv| kv == mark.as_bytes())
}

/// Жива ли группа процессов проверки (только помеченная — см. [`is_our_check_group`]).
pub fn group_alive(pgid: i32) -> bool {
    is_our_check_group(pgid)
}

/// Погасить оставшуюся группу процессов проверки. `true` — была жива.
pub fn kill_group(pgid: i32) -> bool {
    if !is_our_check_group(pgid) {
        return false;
    }
    let _ = desk_claude::command::std_command("kill").args(["-KILL", "--", &format!("-{pgid}")]).stderr(std::process::Stdio::null()).status();
    true
}

fn git_sync(dir: &Path, args: &[&str]) -> Option<String> {
    let out = desk_claude::command::std_command("git").current_dir(dir).args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Недоделанное слияние ветки задачи в `dir`: `MERGE_HEAD` указывает на `head` (коммит ветки
/// задачи или базы при presync) — отменить. Чужое слияние (владелец вливает своё) не трогается.
/// `Some(true)` — отменено, `Some(false)` — слияние чужое, `None` — слияния нет.
pub fn abort_half_merge(dir: &Path, heads: &[&str]) -> Option<bool> {
    let merge_head = git_sync(dir, &["rev-parse", "-q", "--verify", "MERGE_HEAD"])?;
    let ours = heads.iter().filter_map(|h| git_sync(dir, &["rev-parse", "-q", "--verify", &format!("{h}^{{commit}}")])).any(|c| c == merge_head);
    if !ours {
        return Some(false);
    }
    Some(git_sync(dir, &["merge", "--abort"]).is_some())
}

/// Задача после перезапуска (под замком файла доски, из `engine::recover`): ворота шли — убрать
/// хвосты и ждать продолжения. `false` — ворот не было, задача не тронута.
pub fn on_restart(t: &mut Task) -> bool {
    let Some(g) = t.gate.as_mut() else { return false };
    if g.interrupted.is_none() {
        g.interrupted = Some(if g.stage.is_empty() { "presync".into() } else { g.stage.clone() });
    }
    let mut notes = Vec::new();
    let killed = g.pgids.drain(..).filter(|p| kill_group(*p)).count();
    if killed > 0 {
        notes.push(format!("остановлено проверок: {killed}"));
    }
    if let (Some(base), Some(branch)) = (t.base_branch.clone(), t.branch.clone()) {
        if let Some(wt) = t.worktree.as_deref().map(Path::new).filter(|p| p.exists()) {
            if abort_half_merge(wt, &[base.as_str()]) == Some(true) {
                notes.push(format!("недоделанное слияние {base} в ветку задачи отменено"));
            }
        }
        if let Some(repo) = t.repo.as_deref().map(Path::new).filter(|p| p.exists()) {
            match abort_half_merge(repo, &[branch.as_str()]) {
                Some(true) => notes.push(format!("недоделанное слияние {branch} → {base} отменено")),
                Some(false) => notes.push("в основном дереве чужое незаконченное слияние — не трогаю".into()),
                None => {}
            }
        }
    }
    let stage = g.interrupted.clone().unwrap_or_default();
    t.phase_status = Some("ready".into());
    t.phase_at = Some(store::now());
    t.pending_phase = None;
    t.blocked_reason = Some(format!("{RESTART_REASON} (этап {stage}){}; прогоню заново", if notes.is_empty() { String::new() } else { format!(": {}", notes.join("; ")) }));
    if let Some(q) = t.quality.as_mut().filter(|q| q.status == "running") {
        q.status = "interrupted".into();
    }
    t.history.push(store::HistoryEntry { at: store::now(), kind: "gate".into(), text: t.blocked_reason.clone().unwrap_or_default() });
    true
}

/// Задача ждёт продолжения прерванных ворот.
pub fn interrupted(t: &Task) -> bool {
    t.gate.as_ref().is_some_and(|g| g.interrupted.is_some()) && !t.frozen && t.agtx.is_none() && matches!(t.status.as_str(), "planning" | "running" | "review")
}

/// Осиротевшая сессия ревьюера задачи: закрыть открытую и убрать записи из списка чатов.
pub async fn cleanup_reviewer(desk: &Arc<Desk>, pid: &str, id: &str, known: Option<&str>) -> usize {
    let backend = desk.claude();
    let key = quality::review_key(id);
    let mut n = 0;
    let mut live: Vec<String> = backend.active_sessions(Some(pid), TaskFilter::Is(Some(&key))).into_iter().filter(|s| s.task_key.as_deref() == Some(key.as_str())).map(|s| s.id).collect();
    if let Some(sid) = known.filter(|s| backend.session(s).is_some()) {
        if !live.iter().any(|x| x == sid) {
            live.push(sid.to_string());
        }
    }
    for sid in live {
        let _ = backend.interrupt(&sid).await;
        backend.close_session(&sid).await;
        n += 1;
    }
    let stored: Vec<String> = backend.stored_sessions(pid, Some(&key)).into_iter().map(|s| s.sdk_session_id).collect();
    if !stored.is_empty() {
        n += backend.take_stored_sessions(&stored).len();
    }
    n
}

/// Продолжить прерванные ворота: ревьюер убран, ворота с начала, затем слияние. Слияние успело
/// дойти до конца — задача закрывается без повторных проверок.
pub async fn resume(desk: &Arc<Desk>, pid: &str, id: &str) -> anyhow::Result<bool> {
    let ctx = engine::ctx(desk, pid)?;
    let t = desk.board.task(pid, id)?;
    if !interrupted(&t) {
        return Ok(false);
    }
    let g = t.gate.clone().unwrap_or_default();
    let stage = g.interrupted.clone().unwrap_or_default();
    let cleaned = cleanup_reviewer(desk, pid, id, g.review_session.as_deref()).await;
    if cleaned > 0 {
        desk.board.log(pid, id, "gate", &format!("осиротевшая сессия ревьюера убрана ({cleaned})"));
    }
    let _ = desk.board.update_task(pid, id, |t| {
        t.blocked_reason = None;
        if let Some(g) = t.gate.as_mut() {
            g.interrupted = None;
            g.review_session = None;
        }
    });
    let merged = match (&t.repo, &t.base_branch, &t.branch) {
        (Some(r), Some(b), Some(br)) => stage == "merge" && gitops::merged_into(Path::new(r), b, br).await,
        _ => false,
    };
    if merged {
        desk.board.log(pid, id, "gate", "панель перезапущена после слияния — задача закрывается");
        engine::auto_merge(desk, &ctx, &t).await;
        clear(desk, pid, id);
        return Ok(true);
    }
    desk.board.log(pid, id, "gate", &format!("панель перезапущена на этапе {stage} — ворота заново, попытка {}", g.attempt + 1));
    session::curator_note(desk, pid, id, &format!("{RESTART_REASON} (этап {stage}) — прогоняю ворота заново"), false).await;
    if quality::gate_auto(desk, &ctx, id).await {
        let t = desk.board.task(pid, id)?;
        engine::auto_merge(desk, &ctx, &t).await;
    }
    clear(desk, pid, id);
    session::changed(desk, pid);
    Ok(true)
}
