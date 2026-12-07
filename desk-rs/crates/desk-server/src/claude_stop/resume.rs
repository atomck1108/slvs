//! Цикл движка: шаг, остановка чатов, продолжение после сброса.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};

use super::env::StopEnv;
use super::interrupt::interrupt_at_boundary;
use super::state::{Pending, PendingKind};
use super::views::{hhmm, StopNotice};
use super::window::is_claude_subscription;
use super::ClaudeStop;
use crate::claude_api::{SessionState, SessionStatus, TaskFilter};
use crate::types::{DeskEvent, LimitsInfo, PushMessage};

impl ClaudeStop {
    fn session_is_claude(&self, env: &dyn StopEnv, s: &SessionState) -> bool {
        is_claude_subscription(s.model.clone().or_else(|| env.default_model(&s.project_id)).as_deref())
    }

    /// Один шаг: порог, разовые обходы, остановка и продолжение.
    pub async fn tick(self: &Arc<Self>, env: Arc<dyn StopEnv>, info: &LimitsInfo, now: DateTime<Utc>) {
        let (was, is) = self.check(&*env, info, now).await;
        self.finish_overrides(&*env, now).await;
        if !was && is {
            self.on_stop(env.clone(), now).await;
        }
        if was != is {
            env.emit(DeskEvent::ClaudeStop { notice: None });
        }
        let n = self.state.lock().await.queue.len();
        if !is && n > 0 && self.cfg.auto_resume && !self.is_resuming() {
            if was {
                let title = format!("Лимит Claude сброшен — продолжаю {n} {}", chats_word(n));
                self.notify(&*env, &title, "Чаты продолжатся по одному.").await;
            }
            let me = self.clone();
            tokio::spawn(async move { me.run_resume(env).await });
        }
    }

    async fn notify(&self, env: &dyn StopEnv, title: &str, body: &str) {
        env.emit(DeskEvent::ClaudeStop { notice: Some(StopNotice { title: title.into(), body: body.into() }) });
        env.push(PushMessage { title: title.into(), body: body.into(), url: "#/limits".into(), tag: "claude-stop".into() }).await;
    }

    /// Claude остановлен целиком: прервать ходы чатов на границе инструмента, уведомить.
    async fn on_stop(self: &Arc<Self>, env: Arc<dyn StopEnv>, now: DateTime<Utc>) {
        let until = self.stopped_until().await.flatten();
        let backend = env.backend();
        let running: Vec<SessionState> = backend
            .active_sessions(None, TaskFilter::Any)
            .into_iter()
            .filter(|s| matches!(s.status, SessionStatus::Running | SessionStatus::Waiting))
            .filter(|s| self.session_is_claude(&*env, s))
            .collect();
        {
            let mut st = self.state.lock().await;
            if self.cfg.auto_resume {
                for s in &running {
                    if !st.queue.iter().any(|p| p.matches(&s.id, s.sdk_session_id.as_deref())) {
                        st.queue.push(Pending::from_session(s, PendingKind::Interrupted, None, now));
                    }
                }
            }
            self.save(&st);
        }
        for s in running {
            let me = self.clone();
            let backend = backend.clone();
            let env = env.clone();
            let until = until.clone();
            tokio::spawn(async move {
                let interrupted = interrupt_at_boundary(backend, &s.id, Duration::from_secs(600)).await;
                // Есть доступная модель в цепочке — чат продолжается на ней, а не ждёт сброса.
                if !interrupted || env.failover(&s, until).await {
                    // Ход закончился сам и без ошибки — продолжать нечего.
                    let mut st = me.state.lock().await;
                    st.queue.retain(|p| !(p.session_id == s.id && p.kind == PendingKind::Interrupted));
                    me.save(&st);
                }
            });
        }
        let body = if self.cfg.auto_resume { "Идущие ходы прерваны, чаты продолжатся сами после сброса." } else { "Идущие ходы прерваны." };
        self.notify(&*env, &format!("Лимит Claude {} % — остановлено до {}", self.cfg.stop_at, hhmm(until.as_deref())), body).await;
    }

    /// Продолжить чаты из очереди по одному (в порядке остановки), потом подтолкнуть агентов.
    pub async fn run_resume(self: Arc<Self>, env: Arc<dyn StopEnv>) {
        if self.resuming.swap(true, Ordering::SeqCst) {
            return;
        }
        env.emit(DeskEvent::ClaudeStop { notice: None });
        let gap = Duration::from_secs(self.cfg.resume_gap_secs);
        let mut first = true;
        loop {
            if !first {
                tokio::time::sleep(gap).await;
                // Порог ещё раз: если окно снова у 95 %, стоп, остальные ждут.
                let info = env.limits(true).await;
                let (_, stopped) = self.check(&*env, &info, Utc::now()).await;
                if stopped {
                    break;
                }
            }
            if self.stopped_until().await.is_some() {
                break;
            }
            let next = {
                let mut st = self.state.lock().await;
                st.queue.sort_by(|a, b| a.at.cmp(&b.at));
                st.queue.first().cloned()
            };
            let Some(p) = next else { break };
            first = false;
            match self.resume_one(&*env, &p).await {
                Ok(()) => tracing::info!("чат «{}» продолжен после сброса лимита", p.title),
                Err(e) => tracing::warn!("чат «{}» не продолжить: {e:#}", p.title),
            }
            let mut st = self.state.lock().await;
            st.queue.retain(|q| !(q.session_id == p.session_id && q.at == p.at));
            self.save(&st);
            drop(st);
            env.emit(DeskEvent::ClaudeStop { notice: None });
        }
        self.resuming.store(false, Ordering::SeqCst);
        env.emit(DeskEvent::ClaudeStop { notice: None });
    }

    async fn resume_one(&self, env: &dyn StopEnv, p: &Pending) -> anyhow::Result<()> {
        let backend = env.backend();
        let open = backend
            .active_sessions(None, TaskFilter::Any)
            .into_iter()
            .find(|s| s.id == p.session_id || (p.sdk_session_id.is_some() && s.sdk_session_id == p.sdk_session_id));
        let id = match open {
            Some(s) if matches!(s.status, SessionStatus::Closed | SessionStatus::Error) => env.reopen(p).await?,
            Some(s) => s.id,
            None if p.sdk_session_id.is_some() => env.reopen(p).await?,
            None => anyhow::bail!("сессия закрыта и ещё не получила id Claude Code — продолжить нельзя"),
        };
        // Ждём, пока сессия поднимется и закончит то, что начала сама.
        for _ in 0..120 {
            match backend.session(&id).map(|s| s.status) {
                Some(SessionStatus::Idle) => break,
                Some(SessionStatus::Closed | SessionStatus::Error) | None => anyhow::bail!("сессия закрылась"),
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        backend.send(&id, self.message_for(p)).await.map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Фоновый цикл: CLIProxy раз в минуту, пока Claude гоняют (чаты, остановка, очередь), иначе раз
    /// в `poll_secs`; сразу — по `poke` (закончился ход).
    pub fn spawn(self: &Arc<Self>, env: Arc<dyn StopEnv>) -> tokio::task::JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            let mut last: Option<std::time::Instant> = None;
            loop {
                // Первая проверка — сразу при старте (после перезапуска очередь продолжается сама).
                let woke = last.is_none()
                    || tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(20)) => false,
                        _ = me.wake.notified() => true,
                    };
                if !me.cfg.enabled {
                    continue;
                }
                let busy = {
                    let st = me.state.lock().await;
                    st.stopped_since.is_some() || !st.accounts.is_empty() || !st.queue.is_empty()
                } || env.backend().active_sessions(None, TaskFilter::Any).iter().any(|s| matches!(s.status, SessionStatus::Running | SessionStatus::Waiting));
                let every = Duration::from_secs(if busy { 60 } else { me.cfg.poll_secs });
                if !woke && last.is_some_and(|l| l.elapsed() < every) {
                    continue;
                }
                last = Some(std::time::Instant::now());
                let info = env.limits(true).await;
                me.tick(env.clone(), &info, Utc::now()).await;
            }
        })
    }
}

pub(super) fn chats_word(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (1, x) if x != 11 => "чат",
        (2..=4, x) if !(12..=14).contains(&x) => "чата",
        _ => "чатов",
    }
}
