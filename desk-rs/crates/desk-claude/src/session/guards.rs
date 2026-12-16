//! Наблюдение за ходом: первое событие и токен, исчерпанный провайдер, повод сменить модель, защита от петли.

use super::*;

impl DeskSession {

    /// Ход закончился, а модель снова пишет: CLI отвечает отдельным ходом на сообщения, вставленные
    /// в прошлый ход слишком поздно, или сам начинает ход — досчиталась фоновая команда, вернулся
    /// фоновый субагент. Ход открывается заново — статус «работает» (счётчик в шапке), полоса
    /// зависания и «сменить модель и повторить» видят его как обычный.
    pub(super) fn reopen_late_turn(&self, inner: &mut Inner) {
        if inner.turn.is_some() || Self::finished(inner) {
            return;
        }
        let inputs = std::mem::take(&mut inner.late_inputs);
        if inputs.is_empty() {
            self.log("turn", "ход начат CLI сам (фоновая задача или субагент)");
        } else {
            self.log("turn", &format!("ход продолжен: CLI отвечает на сообщения, отправленные посреди прошлого хода ({})", inputs.len()));
        }
        inner.turn = Some(TurnTrack {
            started: Instant::now(),
            first_event: None,
            first_token: None,
            images: inputs.iter().map(|i| i.images.len()).sum(),
            injected: Vec::new(),
            inputs,
        });
        inner.exhausted_interrupted = false;
        inner.loop_guard = Default::default();
        inner.loop_blocked = false;
        inner.loop_interrupted = false;
        let messages = inner.turn.as_ref().map_or(0, |t| t.inputs.len());
        self.set_state(inner, |s| {
            s.status = SessionStatus::Running;
            s.turn = Some(TurnInfo { started_at: now_iso(), first_event_at: None, first_token_at: None, retry: None, error: None, messages, compacting: false });
        });
    }

    /// Событие модели в ходе: первое — в журнал и шапку; не чаще раза в 3 с — `activity` в панель.
    pub(super) fn note_event(&self, inner: &mut Inner, what: &str) {
        let now = Instant::now();
        if let Some(t) = inner.turn.as_mut() {
            if t.first_event.is_none() {
                t.first_event = Some(now);
                let after = ms(now - t.started);
                self.log("turn", &format!("первое событие через {after} мс ({what})"));
                self.set_state(inner, |s| {
                    if let Some(t) = &mut s.turn {
                        t.first_event_at = Some(now_iso());
                    }
                });
            }
        }
        if inner.activity_sent.is_none_or(|t| now - t >= ACTIVITY_EVERY) {
            inner.activity_sent = Some(now);
            self.emit(SessionEvent::Activity { at: now_iso(), what: what.to_string() });
        }
    }

    /// Ошибка провайдера — кончились деньги или квота (`crate::exhaustion`): повторять бесполезно.
    /// Ход прерывается (CLI иначе повторяет запрос до 10 раз), в чате — полоса с причиной по
    /// маршруту модели, панель помечает провайдера исчерпанным. `true` — это была такая ошибка.
    pub(super) fn check_exhausted(&self, inner: &mut Inner, text: &str, status: Option<i64>) -> bool {
        let Some(info) = crate::exhaustion::detect(text, status, inner.state.model.as_deref()) else { return false };
        let again = inner.state.exhausted.as_ref().is_some_and(|e| e.provider == info.provider && e.kind == info.kind);
        if inner.turn.is_some() && !inner.exhausted_interrupted {
            inner.exhausted_interrupted = true;
            self.log("turn", &format!("{} — ход прерван, повторы бесполезны: {}", info.bar_text(), info.detail));
            match self.process.start_request(json!({ "subtype": "interrupt" })) {
                Ok(pending) => {
                    tokio::spawn(async move {
                        let _ = pending.wait().await;
                    });
                }
                Err(e) => tracing::debug!("interrupt не отправлен: {e}"),
            }
        }
        if again {
            return true;
        }
        tracing::warn!("сессия {}: {}", self.id, info.bar_text());
        self.notice(inner, NoticeLevel::Error, info.bar_text());
        self.shared.bus(ManagerEvent::ProviderExhausted {
            session_id: inner.state.id.clone(),
            project_id: inner.state.project_id.clone(),
            model: inner.state.model.clone(),
            info: info.clone(),
        });
        self.raise_failover(inner, crate::failover::from_exhausted(&info));
        self.set_state(inner, |s| s.exhausted = Some(info));
        true
    }

    /// Повод сменить модель по тексту ошибки API (лимит с долгим сбросом, модель недоступна).
    pub(super) fn check_failover(&self, inner: &mut Inner, text: &str, status: Option<i64>) {
        if let Some(t) = crate::failover::detect(text, status, inner.state.model.as_deref()) {
            self.raise_failover(inner, t);
        }
    }

    /// Сообщить панели повод сменить модель — один раз на повод (вид и маршрут). Ход сессия не
    /// прерывает: панель сама «сменит модель и повторит», если в цепочке есть доступная модель.
    pub(super) fn raise_failover(&self, inner: &mut Inner, t: crate::failover::FailoverTrigger) {
        if inner.failover.as_ref().is_some_and(|f| f.kind == t.kind && f.provider == t.provider) {
            return;
        }
        self.log("failover", &format!("{} — {}: {}", crate::failover::headline(&t), t.kind, t.detail));
        let st = &inner.state;
        self.shared.bus(ManagerEvent::Failover {
            session_id: st.id.clone(),
            project_id: st.project_id.clone(),
            task_key: st.task_key.clone(),
            coordinator: st.coordinator,
            model: st.model.clone(),
            trigger: t.clone(),
        });
        inner.failover = Some(t);
    }

    /// Результаты инструментов верхнего уровня: пустой на не-Anthropic маршруте — пометка в журнал
    /// (модель через шлюз могла получить пустоту), и всё — в защиту от петли.
    pub(super) fn check_results(&self, inner: &mut Inner, items: &[ChatItem]) {
        let route = crate::exhaustion::route_of(inner.state.model.as_deref());
        let foreign = route != "claude";
        for item in items {
            let ChatItem::Tool { name, result: Some(result), parent_id: None, status, .. } = item else { continue };
            if result.trim().is_empty() && foreign {
                let model = inner.state.model.clone().unwrap_or_default();
                self.log("tool_result", &format!("{name}: пустой результат ({status:?}) — модель {model}, маршрут {}", crate::exhaustion::route_label(route)));
            }
            if inner.turn.is_some() {
                if let Some(hit) = inner.loop_guard.on_tool_result(name, result, foreign) {
                    self.on_loop(inner, hit);
                }
            }
        }
    }

    /// Модель повторяет одно и то же: полоса, журнал, блок записи на доску; с
    /// `loopGuard.autoInterruptAt` повторов — прерывание хода.
    pub(super) fn on_loop(&self, inner: &mut Inner, hit: crate::loop_guard::Hit) {
        let auto = self.shared.loop_guard.auto_interrupt_at;
        let first = !inner.loop_blocked;
        inner.loop_blocked = true;
        let interrupt = auto > 0 && hit.count >= auto && !inner.loop_interrupted && inner.turn.is_some();
        let label = hit.kind.label();
        if first {
            // Два живых процесса на одном разговоре тоже дают «повторы» — проверяем и пишем.
            let sdk = inner.state.sdk_session_id.clone();
            let twins: Vec<String> = match &sdk {
                Some(sdk) => self.shared.live_sdk.lock().unwrap().iter().filter(|(id, s)| *s == sdk && **id != self.id).map(|(id, _)| id.clone()).collect(),
                None => Vec::new(),
            };
            let twins_text = if twins.is_empty() {
                "других живых сессий на этом разговоре нет".to_string()
            } else {
                format!("на этом же разговоре CLI живут ещё сессии: {} — два процесса пишут один разговор", twins.join(", "))
            };
            tracing::warn!("сессия {}: модель повторяет {label} ({} раз): {}; {twins_text}", self.id, hit.count, hit.what);
            self.log(
                "loop",
                &format!(
                    "модель повторяет {label} ({} раз): {}; модель {}; {twins_text}; запись на доску в этом ходе заблокирована",
                    hit.count,
                    hit.what,
                    inner.state.model.as_deref().unwrap_or("по умолчанию")
                ),
            );
            self.notice(
                inner,
                NoticeLevel::Error,
                format!("Модель повторяет одно и то же ({} раз) — похоже, она не видит результаты инструментов. Запись на доску в этом ходе заблокирована.", hit.count),
            );
        } else {
            self.log("loop", &format!("повтор {}: {label}", hit.count));
        }
        if interrupt {
            inner.loop_interrupted = true;
            self.log("loop", &format!("{} повторов (loopGuard.autoInterruptAt = {auto}) — ход прерван", hit.count));
            self.notice(inner, NoticeLevel::Error, format!("Ход прерван: {} повторов подряд. Смените модель и повторите.", hit.count));
            match self.process.start_request(json!({ "subtype": "interrupt" })) {
                Ok(pending) => {
                    tokio::spawn(async move {
                        let _ = pending.wait().await;
                    });
                }
                Err(e) => tracing::debug!("interrupt не отправлен: {e}"),
            }
        }
        let interrupted = inner.loop_interrupted;
        let at = inner.state.loop_alert.as_ref().map(|a| a.at.clone()).unwrap_or_else(now_iso);
        // Полоса показывает самый длинный повтор; при равенстве — тот, что сработал первым
        // (вызов раньше своего пустого результата).
        let (kind, count, what) = match &inner.state.loop_alert {
            Some(a) if a.count >= hit.count => (a.kind, a.count, a.what.clone()),
            _ => (hit.kind, hit.count, hit.what),
        };
        self.set_state(inner, |s| {
            s.loop_alert = Some(crate::types::LoopAlert { kind, count, what, auto_interrupt_at: auto, interrupted, at })
        });
    }

    /// Хук PreToolUse: после петли запись на доску до конца хода — отказ с объяснением модели.
    pub(super) fn loop_block(&self, input: &Value) -> Option<Value> {
        let tool = input.get("tool_name").and_then(Value::as_str).unwrap_or("");
        if !crate::loop_guard::is_board_write(tool) || !self.inner.lock().unwrap().loop_blocked {
            return None;
        }
        self.log("loop", &format!("{tool} заблокирован: петля в этом ходе"));
        Some(pre_tool_use_deny(
            "Blocked by the S.L.V.S. loop guard: in this turn you repeated the same call or text several times — it looks like you do not see tool results. Writing to the board (send_to_task, move_task, create_task, message_peer, etc.) is forbidden until the end of the turn. Do not repeat calls: end the turn and briefly tell the owner what you see (or do not see) in the tool results.",
        ))
    }

    pub(super) fn note_token(&self, inner: &mut Inner) {
        let now = Instant::now();
        let Some(t) = inner.turn.as_mut() else { return };
        if t.first_token.is_some() {
            return;
        }
        t.first_token = Some(now);
        let after = ms(now - t.started);
        self.log("turn", &format!("первый текст через {after} мс"));
        self.set_state(inner, |s| {
            if let Some(t) = &mut s.turn {
                t.first_token_at = Some(now_iso());
            }
        });
    }
}
