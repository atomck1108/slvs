//! Действия над очередью и учётками: сообщение при остановке, обходы, «продолжить сейчас».

use chrono::{DateTime, Utc};

use super::env::StopEnv;
use super::state::{Pending, PendingKind, Snooze, SnoozeKind, StoppedAccount};
use super::views::{hhmm, Blocked};
use super::window::{hits, iso, parse_time, resume_at};
use super::ClaudeStop;
use crate::claude_api::{OutgoingMessage, SessionState, SessionStatus};
use crate::types::{DeskEvent, LimitsInfo};

/// Управляющий API CLIProxy или ошибка, если ключа нет.
fn require_proxy(env: &dyn StopEnv) -> anyhow::Result<std::sync::Arc<dyn super::proxy::Proxy>> {
    env.proxy().ok_or_else(|| anyhow::anyhow!("Нет CLIPROXY_MANAGEMENT_KEY"))
}

impl ClaudeStop {
    fn blocked_text(&self, until: Option<&str>, queued: bool) -> String {
        let tail = if queued && self.cfg.auto_resume { " Сообщение уйдёт само после сброса." } else { "" };
        format!("Лимит Claude {} % — остановлено до {} (сброс окна).{tail}", self.cfg.stop_at, hhmm(until))
    }

    /// Сообщение в чат с моделью Claude во время остановки: в очередь, ход не начинается.
    /// `None` — Claude не остановлен (или модель не Claude), можно отправлять.
    pub async fn gate(&self, session: &SessionState, model_is_claude: bool, message: &OutgoingMessage, now: DateTime<Utc>) -> Option<Blocked> {
        if !model_is_claude || !self.cfg.enabled {
            return None;
        }
        let mut st = self.state.lock().await;
        st.stopped_since.as_ref()?;
        let until = st.earliest_resume();
        // Владелец написал сам — прерванный ход не продолжать, вместо него уйдёт это сообщение.
        st.queue.retain(|p| !(p.matches(&session.id, session.sdk_session_id.as_deref()) && p.kind == PendingKind::Interrupted));
        if self.cfg.auto_resume {
            st.queue.push(Pending::from_session(session, PendingKind::Blocked, Some(message.clone().into()), now));
        }
        self.save(&st);
        Some(Blocked { error: self.blocked_text(until.as_deref(), self.cfg.auto_resume), claude_stop: true, queued: self.cfg.auto_resume, until })
    }

    /// Владелец что-то сделал с чатом (написал, сменил модель, закрыл): не продолжать его сам.
    pub async fn touched(&self, id: &str, sdk: Option<&str>) -> bool {
        let mut st = self.state.lock().await;
        let before = st.queue.len();
        st.queue.retain(|p| !p.matches(id, sdk));
        let changed = st.queue.len() != before;
        if changed {
            self.save(&st);
        }
        changed
    }

    /// Учётка: «Возобновить сейчас» (`resume`) или «Не останавливать до сброса» (`snooze`).
    pub async fn account_action(&self, env: &dyn StopEnv, id: &str, action: &str, info: Option<&LimitsInfo>, now: DateTime<Utc>) -> anyhow::Result<()> {
        let mut st = self.state.lock().await;
        let rec = st.accounts.get(id).cloned();
        let until = match (&rec, action) {
            (Some(r), "snooze") => r.resume_at.clone(),
            (None, "snooze") => {
                let acc = info.and_then(|i| i.accounts.iter().find(|a| a.id == id)).ok_or_else(|| anyhow::anyhow!("Нет такой учётки"))?;
                let h = hits(acc, self.cfg.stop_at.saturating_sub(15).max(1), now, None);
                if h.is_empty() {
                    anyhow::bail!("Окна учётки далеко от порога — откладывать нечего");
                }
                iso(resume_at(&h, now))
            }
            (Some(r), "resume") => r.resume_at.clone(),
            (None, "resume") => anyhow::bail!("Учётка не остановлена"),
            _ => anyhow::bail!("Неизвестное действие: {action}"),
        };
        if let Some(r) = &rec {
            if r.in_proxy {
                let p = require_proxy(env)?;
                p.set_disabled(id, false).await?;
            }
            st.accounts.remove(id);
        }
        let kind = if action == "snooze" { SnoozeKind::UntilReset } else { SnoozeKind::ResumedNow };
        st.snoozes.insert(id.to_string(), Snooze { kind, since: iso(now), until });
        if st.stopped_since.is_some() && st.accounts.is_empty() {
            st.stopped_since = None;
        }
        self.save(&st);
        drop(st);
        env.emit(DeskEvent::ClaudeStop { notice: None });
        self.poke();
        Ok(())
    }

    /// Разовое «Всё равно отправить»: включить учётку с наименьшей загрузкой на один ход сессии.
    /// Ход уходит сразу; после хода учётка снова выключается (`tick`).
    pub async fn override_send(&self, env: &dyn StopEnv, session_id: &str, message: OutgoingMessage, now: DateTime<Utc>) -> anyhow::Result<()> {
        {
            let mut st = self.state.lock().await;
            let top = |r: &StoppedAccount| r.hits.first().map_or(0.0, |h| h.percent);
            let pick = st.accounts.iter().min_by(|a, b| top(a.1).total_cmp(&top(b.1))).map(|(id, r)| (id.clone(), r.in_proxy));
            if let Some((id, in_proxy)) = pick {
                if in_proxy {
                    let p = require_proxy(env)?;
                    p.set_disabled(&id, false).await?;
                }
                if let Some(r) = st.accounts.get_mut(&id) {
                    r.override_session = Some(session_id.to_string());
                    r.override_at = Some(iso(now));
                }
            }
            let sdk = env.backend().session(session_id).and_then(|s| s.sdk_session_id);
            st.queue.retain(|p| !p.matches(session_id, sdk.as_deref()));
            self.save(&st);
        }
        env.backend().send(session_id, message).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        env.emit(DeskEvent::ClaudeStop { notice: None });
        Ok(())
    }

    /// «Продолжить сейчас» из баннера чата: то, что ждёт в очереди, — разовым обходом.
    pub async fn continue_now(&self, env: &dyn StopEnv, session_id: &str, now: DateTime<Utc>) -> anyhow::Result<()> {
        let p = {
            let st = self.state.lock().await;
            st.queue.iter().find(|p| p.session_id == session_id).cloned()
        };
        let Some(p) = p else { anyhow::bail!("Этот чат ничего не ждёт") };
        let message = self.message_for(&p);
        if self.stopped_until().await.is_some() {
            self.override_send(env, session_id, message, now).await
        } else {
            self.touched(session_id, None).await;
            env.backend().send(session_id, message).await.map_err(|e| anyhow::anyhow!("{e}"))
        }
    }

    pub(super) fn message_for(&self, p: &Pending) -> OutgoingMessage {
        match (&p.kind, &p.message) {
            (PendingKind::Blocked, Some(m)) => m.clone().into(),
            _ => OutgoingMessage {
                display_text: self.cfg.continue_text.clone(),
                with_context: false,
                prompt: self.cfg.continue_text.clone(),
                images: vec![],
                attachments: vec![],
            },
        }
    }

    /// Разовые обходы: ход закончился — учётку снова выключить.
    pub(super) async fn finish_overrides(&self, env: &dyn StopEnv, now: DateTime<Utc>) {
        let backend = env.backend();
        let mut st = self.state.lock().await;
        let mut changed = false;
        let ids: Vec<String> = st.accounts.keys().cloned().collect();
        for id in ids {
            let Some(r) = st.accounts.get(&id).cloned() else { continue };
            let Some(sid) = r.override_session.clone() else { continue };
            let started = parse_time(r.override_at.as_deref()).unwrap_or(now);
            let busy = backend.session(&sid).is_some_and(|s| matches!(s.status, SessionStatus::Running | SessionStatus::Waiting | SessionStatus::Starting));
            if busy || now - started < chrono::Duration::seconds(10) {
                continue;
            }
            if r.in_proxy {
                if let Some(p) = env.proxy() {
                    if let Err(e) = p.set_disabled(&id, true).await {
                        tracing::warn!("CLIProxy: не выключить {} после разового хода: {e:#}", r.label);
                        continue;
                    }
                }
            }
            if let Some(r) = st.accounts.get_mut(&id) {
                r.override_session = None;
                r.override_at = None;
                changed = true;
            }
        }
        if changed {
            self.save(&st);
        }
    }
}
