// Владелец в панели: пока вкладка на экране и недавно было действие (клавиатура, мышь, касание),
// раз в минуту лёгкий пинг `POST /api/telegram/presence`. Сервер не шлёт в Telegram карточки и
// сообщения кураторов, пока пинг свежий (`desk-server/src/telegram/noise.rs`).
import { useEffect, useRef } from 'react';
import { api } from '../api.ts';
import { useVisibleInterval } from '../useVisibleInterval.ts';

/** Действие владельца считается недавним столько, мс. */
const ACTIVE_MS = 2 * 60_000;
/** Пинг не чаще, мс. */
const PING_MS = 60_000;

export function useOwnerPresence(): void {
  const lastInput = useRef(Date.now());
  const lastPing = useRef(0);
  const ping = () => {
    if (document.visibilityState === 'hidden' || Date.now() - lastInput.current > ACTIVE_MS) return;
    lastPing.current = Date.now();
    void api('/api/telegram/presence', { method: 'POST', json: {} }).catch(() => undefined);
  };
  const pingRef = useRef(ping);
  pingRef.current = ping;
  useEffect(() => {
    const onInput = () => {
      lastInput.current = Date.now();
      // Вернулся после паузы — отметиться сразу, не ждать таймера.
      if (Date.now() - lastPing.current >= PING_MS) pingRef.current();
    };
    const events = ['keydown', 'pointerdown', 'touchstart', 'wheel'] as const;
    for (const e of events) window.addEventListener(e, onInput, { passive: true, capture: true });
    return () => {
      for (const e of events) window.removeEventListener(e, onInput, { capture: true });
    };
  }, []);
  useVisibleInterval(ping, PING_MS);
}
