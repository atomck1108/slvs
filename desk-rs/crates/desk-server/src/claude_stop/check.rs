//! Сверка учёток с порогом и состояние для панели.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use super::env::StopEnv;
use super::state::{Snooze, SnoozeKind, StoppedAccount};
use super::views::{AccountView, StopStatus};
use super::window::{hits, is_claude_account, iso, parse_time, resume_at};
use super::ClaudeStop;
use crate::types::{LimitAccount, LimitsInfo};

impl ClaudeStop {
    /// Сверить учётки с порогом: выключить дошедшие, включить сброшенные. Возвращает
    /// (был остановлен целиком, стал остановлен целиком).
    pub async fn check(&self, env: &dyn StopEnv, info: &LimitsInfo, now: DateTime<Utc>) -> (bool, bool) {
        let proxy = env.proxy();
        let mut st = self.state.lock().await;
        let was = st.stopped_since.is_some();
        if !self.cfg.enabled || !info.ok {
            return (was, was);
        }
        let claude: Vec<&LimitAccount> = info.accounts.iter().filter(|a| is_claude_account(a)).collect();
        // Учётки, которых больше нет в CLIProxy.
        st.accounts.retain(|id, _| claude.iter().any(|a| &a.id == id));
        st.snoozes.retain(|id, s| claude.iter().any(|a| &a.id == id) && parse_time(Some(&s.until)).is_some_and(|u| u > now));
        // Включённые сейчас: в `info` они ещё выключены.
        let mut enabled_now: HashSet<String> = HashSet::new();
        for a in &claude {
            let id = a.id.clone();
            if let Some(rec) = st.accounts.get(&id).cloned() {
                if rec.in_proxy && !a.disabled && rec.override_session.is_none() {
                    // Включили в обход панели (владелец сам): до сброса не трогаем.
                    st.accounts.remove(&id);
                    st.snoozes.insert(id.clone(), Snooze { kind: SnoozeKind::OwnerEnabled, since: iso(now), until: rec.resume_at.clone() });
                    tracing::info!("учётку Claude {} включили вручную — не останавливаю до {}", rec.label, rec.resume_at);
                    continue;
                }
                if parse_time(Some(&rec.resume_at)).is_some_and(|r| r <= now) {
                    let fresh = hits(a, self.cfg.stop_at, now, parse_time(Some(&rec.stopped_at)));
                    if fresh.is_empty() {
                        if rec.in_proxy {
                            if let Some(p) = &proxy {
                                if let Err(e) = p.set_disabled(&id, false).await {
                                    tracing::warn!("CLIProxy: не включить {}: {e:#}", rec.label);
                                    continue;
                                }
                            }
                        }
                        tracing::info!("окно сброшено — учётка Claude {} снова включена", rec.label);
                        st.accounts.remove(&id);
                        enabled_now.insert(id.clone());
                    } else if let Some(r) = st.accounts.get_mut(&id) {
                        r.resume_at = iso(resume_at(&fresh, now));
                        r.hits = fresh;
                    }
                }
                continue;
            }
            if a.disabled {
                continue; // выключил владелец
            }
            if let Some(s) = st.snoozes.get(&id) {
                let newer = parse_time(a.observed_at.as_deref()).zip(parse_time(Some(&s.since))).is_some_and(|(o, s)| o > s);
                if s.kind != SnoozeKind::ResumedNow || !newer {
                    continue;
                }
                st.snoozes.remove(&id);
            }
            let h = hits(a, self.cfg.stop_at, now, None);
            if h.is_empty() {
                continue;
            }
            let (in_proxy, proxy_error) = match &proxy {
                Some(p) => match p.set_disabled(&id, true).await {
                    Ok(()) => (true, None),
                    Err(e) => (false, Some(format!("{e:#}"))),
                },
                None => (false, Some("Нет CLIPROXY_MANAGEMENT_KEY: CLIProxy не выключить".into())),
            };
            tracing::info!("учётка Claude {}: {} {:.0} % — остановлена (CLIProxy: {})", a.label, h[0].label, h[0].percent, in_proxy);
            st.accounts.insert(
                id,
                StoppedAccount {
                    label: a.label.clone(),
                    stopped_at: iso(now),
                    resume_at: iso(resume_at(&h, now)),
                    hits: h,
                    in_proxy,
                    proxy_error,
                    override_session: None,
                    override_at: None,
                },
            );
        }
        let all = !claude.is_empty() && !st.accounts.is_empty() && claude.iter().all(|a| st.accounts.contains_key(&a.id) || (a.disabled && !enabled_now.contains(&a.id)));
        match (was, all) {
            (false, true) => st.stopped_since = Some(iso(now)),
            (true, false) => st.stopped_since = None,
            _ => {}
        }
        self.save(&st);
        (was, all)
    }

    /// Состояние для панели.
    pub async fn status(&self, info: Option<&LimitsInfo>, now: DateTime<Utc>) -> StopStatus {
        let st = self.state.lock().await;
        let mut accounts = Vec::new();
        for a in info.map(|i| i.accounts.iter().filter(|a| is_claude_account(a)).collect::<Vec<_>>()).unwrap_or_default() {
            let rec = st.accounts.get(&a.id);
            let snooze = st.snoozes.get(&a.id);
            let state = match (rec, snooze) {
                (Some(r), _) if r.in_proxy => "stopped",
                (Some(_), _) => "gate",
                (None, _) if a.disabled => "owner_disabled",
                (None, Some(_)) => "snoozed",
                _ => "ok",
            };
            let top = rec.and_then(|r| r.hits.first().cloned()).or_else(|| {
                let mut all = hits(a, 0, now, None);
                all.retain(|h| h.percent > 0.0);
                all.into_iter().next()
            });
            accounts.push(AccountView {
                id: a.id.clone(),
                label: a.label.clone(),
                state: state.into(),
                top,
                resume_at: rec.map(|r| r.resume_at.clone()),
                snooze_until: snooze.map(|s| s.until.clone()),
                proxy_error: rec.and_then(|r| r.proxy_error.clone()),
            });
        }
        let mut queue = st.queue.clone();
        queue.sort_by(|a, b| a.at.cmp(&b.at));
        StopStatus {
            enabled: self.cfg.enabled,
            stop_at: self.cfg.stop_at,
            stopped: st.stopped_since.is_some(),
            until: st.stopped_since.as_ref().and_then(|_| st.earliest_resume()),
            since: st.stopped_since.clone(),
            fallback_model: self.cfg.fallback_model.clone(),
            auto_resume: self.cfg.auto_resume,
            accounts,
            queue,
            resuming: self.is_resuming(),
        }
    }
}
