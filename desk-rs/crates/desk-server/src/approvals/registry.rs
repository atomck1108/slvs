use std::collections::VecDeque;
use std::sync::Mutex;

use super::model::{Approval, ApprovalKind, ApprovalState, Claim, DecideReply};
use crate::claude_api::{ClaudeBackend, PermissionAnswer, PermissionStatus};
use crate::types::DeskEvent;
use crate::util::{iso_now, now_millis, Bus};

/// Сколько решённых запросов помнить (чтобы опоздавший ответ получил `already`).
const KEEP_RESOLVED: usize = 300;
const KEEP_RESOLVED_MS: i64 = 6 * 60 * 60 * 1000;

fn target_state(kind: ApprovalKind, answer: &PermissionAnswer) -> ApprovalState {
    match (answer, kind) {
        (PermissionAnswer::Deny { .. }, _) => ApprovalState::Denied,
        (PermissionAnswer::Allow { .. }, ApprovalKind::Tool) => ApprovalState::Allowed,
        (PermissionAnswer::Allow { .. }, _) => ApprovalState::Answered,
    }
}

// ---------- реестр ----------

pub struct Approvals {
    items: Mutex<VecDeque<Approval>>,
    bus: Bus,
}

impl Approvals {
    pub fn new(bus: Bus) -> Approvals {
        Approvals { items: Mutex::new(VecDeque::new()), bus }
    }

    /// Ждущие решения, старые первыми.
    pub fn pending(&self) -> Vec<Approval> {
        self.items.lock().unwrap().iter().filter(|a| a.state == ApprovalState::Pending).cloned().collect()
    }

    pub fn get(&self, id: &str) -> Option<Approval> {
        self.items.lock().unwrap().iter().find(|a| a.id == id).cloned()
    }

    fn kind_of(&self, id: &str) -> Option<ApprovalKind> {
        self.items.lock().unwrap().iter().find(|a| a.id == id).map(|a| a.kind)
    }

    /// Новый запрос; тот же id второй раз не добавляется. Шлёт `approval-new`.
    pub fn add(&self, approval: Approval) -> Option<Approval> {
        {
            let mut items = self.items.lock().unwrap();
            if items.iter().any(|a| a.id == approval.id) {
                return None;
            }
            let now = now_millis();
            items.retain(|a| a.state == ApprovalState::Pending || now - a.decided_ms < KEEP_RESOLVED_MS);
            while items.len() >= KEEP_RESOLVED {
                match items.iter().position(|a| a.state != ApprovalState::Pending) {
                    Some(i) => {
                        items.remove(i);
                    }
                    None => break,
                }
            }
            items.push_back(approval.clone());
        }
        self.bus.emit(DeskEvent::ApprovalNew { approval: Box::new(approval.clone()) });
        Some(approval)
    }

    fn settle(&self, id: &str, state: ApprovalState, by: Option<&str>) -> Claim {
        let mut items = self.items.lock().unwrap();
        let Some(a) = items.iter_mut().find(|a| a.id == id) else { return Claim::NotFound };
        if a.state != ApprovalState::Pending {
            return Claim::Already(a.clone());
        }
        a.state = state;
        a.by = by.map(String::from);
        a.decided_at = Some(iso_now());
        a.decided_ms = now_millis();
        Claim::Won(a.clone())
    }

    /// Compare-and-set: `pending` → `state`. Решает только первый вызов.
    pub fn claim(&self, id: &str, state: ApprovalState, by: &str) -> Claim {
        self.settle(id, state, Some(by))
    }

    /// Решить запрос без CLI (предложение правила): compare-and-set и `approval-resolved`.
    pub fn resolve(&self, id: &str, state: ApprovalState, by: &str) -> Claim {
        let c = self.claim(id, state, by);
        if let Claim::Won(a) = &c {
            self.emit_resolved(a);
        }
        c
    }

    fn emit_resolved(&self, a: &Approval) {
        self.bus.emit(DeskEvent::ApprovalResolved {
            id: a.id.clone(),
            session_id: a.session_id.clone(),
            state: a.state,
            by: a.by.clone(),
            at: a.decided_at.clone(),
        });
    }

    /// Карточка в сессии больше не ждёт (ответ мимо реестра, отзыв CLI, закрытие сессии).
    /// Возвращает запрос, если это его закрыло.
    pub fn resolved_by_session(&self, request_id: &str, status: PermissionStatus) -> Option<Approval> {
        let kind = self.kind_of(request_id)?;
        let state = match status {
            PermissionStatus::Pending => return None,
            PermissionStatus::Allowed if kind == ApprovalKind::Tool => ApprovalState::Allowed,
            PermissionStatus::Allowed => ApprovalState::Answered,
            PermissionStatus::Denied => ApprovalState::Denied,
            PermissionStatus::Cancelled => ApprovalState::Expired,
        };
        let by = (state != ApprovalState::Expired).then_some("chat");
        match self.settle(request_id, state, by) {
            Claim::Won(a) => {
                self.emit_resolved(&a);
                Some(a)
            }
            _ => None,
        }
    }

    /// Ответить на запрос. Первый ответ доходит до CLI, остальные — `already: true`.
    pub async fn decide(&self, backend: &dyn ClaudeBackend, id: &str, answer: PermissionAnswer, by: &str) -> Result<DecideReply, DecideError> {
        let kind = self.kind_of(id).ok_or(DecideError::NotFound)?;
        let claimed = match self.claim(id, target_state(kind, &answer), by) {
            Claim::NotFound => return Err(DecideError::NotFound),
            Claim::Already(a) => return Ok(a.reply_of(true)),
            Claim::Won(a) => a,
        };
        match backend.answer(&claimed.session_id, id, answer).await {
            Ok(()) => {
                self.emit_resolved(&claimed);
                Ok(claimed.reply_of(false))
            }
            Err(e) => {
                // Сессия уже не ждёт (закрыта, CLI отозвал запрос): решать больше нечего.
                tracing::info!("запрос {id}: CLI не принял ответ: {e}");
                let expired = {
                    let mut items = self.items.lock().unwrap();
                    let a = items.iter_mut().find(|a| a.id == id).expect("запрос в реестре");
                    a.state = ApprovalState::Expired;
                    a.by = None;
                    a.clone()
                };
                self.emit_resolved(&expired);
                Ok(expired.reply_of(true))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecideError {
    NotFound,
}

