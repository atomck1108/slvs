//! Сообщения куратору и от владельца: заметки доски, доставка, чат панели.

use std::sync::Arc;

use anyhow::anyhow;

use crate::claude_api::{OutgoingMessage, SessionState};
use crate::Desk;

use super::super::memory::Agent;
use super::super::wake::Wake;
use super::super::{prompts, store, wake_subs};
use super::{alive, ensure_curator};

/// Заметка куратору о задаче. `wake` — класс события ([`Wake`]; `true` — `Now`, `false` — `Info`).
pub async fn curator_note(desk: &Arc<Desk>, pid: &str, task_id: &str, what: &str, wake: impl Into<Wake>) {
    curator_note_files(desk, pid, task_id, what, wake, &[]).await;
}

/// Заметка куратору с файлами агента: картинки — блоками image модели и превью в ленте куратора.
pub async fn curator_note_files(desk: &Arc<Desk>, pid: &str, task_id: &str, what: &str, wake: impl Into<Wake>, files: &[String]) {
    let kind = wake.into();
    let Ok(t) = desk.board.task(pid, task_id) else { return };
    desk.board.log(pid, task_id, "note", what);
    // Пункты, подписанные неявно (ждут задач «#N ●»), — до отметок этого события.
    let before = desk.board.memory.with(pid, &Agent::Curator, |m| wake_subs::implicit_steps(&m.plan));
    // Журнал доски в записях куратора и отметки «#N ✓/●» в пунктах его плана.
    let notes = super::super::memory::board_event(desk, pid, task_id, what);
    super::super::memory::notify_plan(desk, pid, &Agent::Curator, &notes).await;
    // Подписки куратора (`wake_on`) и последняя готовая задача ждущего пункта будят его.
    let hits = wake_subs::on_task_event(desk, pid, task_id, kind, &before);
    let mut text = prompts::note(&t, what);
    if !hits.is_empty() {
        text.push_str(&format!(" [разбудило: {}]", hits.join("; ")));
    }
    post_curator_kind(desk, pid, &text, kind, !hits.is_empty(), files).await;
}

/// Сообщение куратору: будит его (между ходами — очередь сессии), если можно; иначе — заметка в
/// ленте и во входящих (`get_notifications`).
pub async fn post_curator(desk: &Arc<Desk>, pid: &str, text: &str, wake: bool) {
    post_curator_kind(desk, pid, text, wake.into(), false, &[]).await;
}

/// `subscribed` — событие совпало с подпиской куратора: будит, даже если само информационное.
pub async fn post_curator_kind(desk: &Arc<Desk>, pid: &str, text: &str, kind: Wake, subscribed: bool, files: &[String]) {
    // Фильтр пробуждений; события, которые будят, копятся и уходят куратору одним сообщением (`wake.rs`).
    if let Some(wake) = super::super::wake::take(desk, pid, text, kind, subscribed, files) {
        deliver_curator(desk, pid, text, wake, files).await;
    }
}

/// Доставить сообщение куратору сейчас (без очереди событий).
pub async fn deliver_curator(desk: &Arc<Desk>, pid: &str, text: &str, wake: bool, files: &[String]) {
    let board = &desk.board;
    let curator = board.get(pid).curator.clone();
    let backend = desk.claude();
    let live = alive(desk, curator.session_id.as_deref());
    if wake && desk.config().board.wake_curator && (live.is_some() || curator.sdk_session_id.is_some()) {
        let id = match live {
            Some(s) => Some(s.id),
            None => ensure_curator(desk, pid, None).await.ok().map(|s| s.id),
        };
        if let Some(id) = id {
            let (images, attachments) = crate::uploads::files_for_message(&desk.paths.data_dir, files);
            // Без своей метки (`[доска]`, `[MCP]`…) — метка панели: это не владелец, и лента покажет
            // служебной строкой (итог секретного файла и т. п.).
            let text = if text.starts_with('[') { text.to_string() } else { format!("{} {text}", crate::claude_api::PANEL_MARK) };
            let msg = OutgoingMessage { display_text: text.clone(), with_context: false, prompt: text, images, attachments };
            let msg = super::super::memory::prepare_for(desk, pid, &super::super::memory::Agent::Curator, msg);
            if backend.send(&id, msg).await.is_ok() {
                board.metrics.wake(pid, super::super::metrics::WAKE_EVENT);
                return;
            }
        }
    }
    if let Some(s) = alive(desk, curator.session_id.as_deref()) {
        let _ = backend.post_notice(&s.id, text).await;
    }
    let _ = board.update(pid, |b| {
        b.curator.inbox.push(store::HistoryEntry { at: store::now(), kind: "note".into(), text: store::clip(text, 2000) });
        let n = b.curator.inbox.len();
        if n > 100 {
            b.curator.inbox.drain(..n - 100);
        }
    });
}

/// Сообщение владельца куратору не из панели (реплай в Telegram): тем же путём, что `session_message`
/// панели — поднять куратора, запасная модель, лимит Claude, план и передача дел, очередь сессии,
/// если идёт ход. `files` — пути во вложениях проекта. Возвращает сессию, куда ушло сообщение.
pub async fn owner_to_curator(desk: &Arc<Desk>, pid: &str, display: &str, files: &[String]) -> anyhow::Result<String> {
    let state = ensure_curator(desk, pid, None).await?;
    let backend = desk.claude();
    let (images, attachments) = crate::uploads::files_for_message(&desk.paths.data_dir, files);
    let lines = files
        .iter()
        .map(|p| format!("[Вложение: {} — {p}]", std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
        .collect::<Vec<_>>()
        .join("\n");
    let prompt = [display.to_string(), lines].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
    let message = OutgoingMessage { display_text: display.to_string(), with_context: false, prompt, images, attachments };
    desk.failover.before_send(crate::failover_desk::DeskFailoverEnv::shared(desk), &state).await;
    let state = backend.session(&state.id).unwrap_or(state);
    if crate::claude_stop_desk::gate_message(desk, &state, &message, false).await.map_err(|e| anyhow!("{}", e.message()))? {
        return Ok(state.id);
    }
    let (id, message) = owner_message(desk, &state, message).await;
    backend.send(&id, message).await.map_err(|e| anyhow!("{e}"))?;
    Ok(id)
}

/// Сообщение владельца куратору или агенту задачи (чат панели): запомнить его, у куратора —
/// уступить активному режиму, ответ на единственный открытый вопрос по пункту плана — в пункт,
/// при выполненном плане или новой теме — `/clear` в том же чате; в начало — план и передача дел.
/// Возвращает сессию, куда отправлять (после новой части — новую), и сообщение.
pub async fn owner_message(desk: &Arc<Desk>, state: &SessionState, msg: OutgoingMessage) -> (String, OutgoingMessage) {
    use super::super::memory::{self, Agent};
    let Some(agent) = Agent::of(desk, state) else { return (state.id.clone(), msg) };
    let pid = state.project_id.as_str();
    let target = state.clone();
    if agent == Agent::Curator {
        super::super::autopilot::owner_wrote(desk, pid);
        desk.board.metrics.wake(pid, super::super::metrics::WAKE_OWNER);
        let plan = desk.board.memory.get(pid, &agent).plan;
        let open = memory::owner_questions(&plan);
        if open.len() == 1 {
            let item = open[0].id;
            memory::answer_item(desk, pid, item, &msg.display_text);
            memory::notify_plan(desk, pid, &agent, &[format!("пункт {item}: ответ получен")]).await;
        }
        super::super::context::maybe_clear_before_owner(desk, state, &msg.display_text).await;
    } else if let Agent::Chat(_) = &agent {
        // Обычный чат: ответ на единственный открытый вопрос по пункту — в пункт, как у куратора.
        let plan = desk.board.memory.get(pid, &agent).plan;
        let open = memory::owner_questions(&plan);
        if open.len() == 1 {
            let item = open[0].id;
            memory::answer_item_for(desk, pid, &agent, item, &msg.display_text);
        }
    }
    memory::note_owner(desk, &target, &msg.display_text);
    let msg = memory::prepare(desk, &target, msg);
    (target.id, msg)
}
