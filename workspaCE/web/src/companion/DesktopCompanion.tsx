// Страница окна компаньона на рабочем столе (`/?companion=desktop`, окно `companion` приложения).
// Только аватар на прозрачном фоне: реплики и движения приходят из панели (`desktop.ts`), касания —
// свои; 💬 — мини-чат с аватаром (`DesktopChat.tsx`, открыт по умолчанию, закрытый окно помнит). Перетащить окно — долгое нажатие на модель или ручка ⠿; размер — уголок справа снизу.
// Раз в 200 мс окно сообщает приложению, где модель и кнопки: клики мимо них уходят окнам под ним.

import { lazy, Suspense, useEffect, useRef, useState } from 'react';

import { tauriInvoke } from '../links.ts';
import { useCompanionSettings, voiceConfig } from './CompanionDock.tsx';
import { DesktopChat } from './DesktopChat.tsx';
import { desktopWindow, hitRects, pad, readChatOpen, sameRects, saveChatOpen, startDesktopReceiver, type DesktopState, type Rect } from './desktop.ts';
import { initiativeConfig } from './initiative.ts';
import { outfitSource } from './outfits.ts';
import type { CompanionStage } from './stage.ts';
import type { SayEntry } from './tags.ts';
import './Companion.css';

const LazyCompanion = lazy(() => import('./Companion.tsx'));
const NO_LOG: SayEntry[] = [];
const NO_BG = { className: '' };
/** Долгое нажатие на модель (мс) без сдвига дальше MOVE_SLOP (px) — перетаскивание окна. */
export const LONG_PRESS = 450;
export const MOVE_SLOP = 6;
/** Поле вокруг модели, которое ещё ловит мышь (px). */
const MODEL_PAD = 10;

function rectOf(el: Element): Rect {
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.top, w: r.width, h: r.height };
}

export function DesktopCompanion() {
  const settings = useCompanionSettings();
  const s = settings.data;
  const model = s?.enabled && s.hasModel ? outfitSource(s) : null;
  const root = useRef<HTMLDivElement>(null);
  const stage = useRef<CompanionStage | null>(null);
  const [win, setWin] = useState<DesktopState>({ open: true, onTop: true });
  const [chat, setChatState] = useState(readChatOpen);
  const setChat = (open: boolean) => {
    setChatState(open);
    saveChatOpen(open);
  };

  useEffect(() => {
    document.documentElement.classList.add('desk-companion-page');
    document.title = 'S.L.V.S. — компаньон';
    void desktopWindow('state')
      .then((r) => r && setWin(r))
      .catch(() => undefined);
    return startDesktopReceiver();
  }, []);

  // Где модель и кнопки: клики мимо — окнам под компаньоном. Пока модели нет — окно ловит мышь целиком.
  useEffect(() => {
    const invoke = tauriInvoke();
    if (!invoke) return;
    let last: number[][] | null = null;
    const t = setInterval(() => {
      const el = root.current;
      if (!el || document.hidden) return;
      const box = stage.current?.screenBox() ?? null;
      const rects = box ? hitRects([pad(box, MODEL_PAD), ...[...el.querySelectorAll('[data-hit], .companion-say, .companion-note')].map(rectOf)]) : [];
      if (last && sameRects(last, rects)) return;
      last = rects;
      void invoke('companion_hit', { rects }).catch(() => undefined);
    }, 200);
    return () => clearInterval(t);
  }, []);

  // Долгое нажатие на модель — перетаскивание окна (короткое и поглаживание остаются касаниями).
  useEffect(() => {
    const el = root.current;
    const invoke = tauriInvoke();
    if (!el || !invoke) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let start: { x: number; y: number } | null = null;
    const cancel = () => {
      clearTimeout(timer);
      start = null;
    };
    const down = (e: PointerEvent) => {
      if (e.button !== 0 || !(e.target instanceof HTMLCanvasElement)) return;
      start = { x: e.clientX, y: e.clientY };
      clearTimeout(timer);
      timer = setTimeout(() => {
        start = null;
        void invoke('companion_drag').catch(() => undefined);
      }, LONG_PRESS);
    };
    const move = (e: PointerEvent) => {
      if (start && Math.hypot(e.clientX - start.x, e.clientY - start.y) > MOVE_SLOP) cancel();
    };
    el.addEventListener('pointerdown', down);
    addEventListener('pointermove', move);
    addEventListener('pointerup', cancel);
    addEventListener('pointercancel', cancel);
    return () => {
      cancel();
      el.removeEventListener('pointerdown', down);
      removeEventListener('pointermove', move);
      removeEventListener('pointerup', cancel);
      removeEventListener('pointercancel', cancel);
    };
  }, []);

  const drag = (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    void tauriInvoke()?.('companion_drag').catch(() => undefined);
  };

  // Уголок: размер по сдвигу указателя от места нажатия (левый верхний угол окна стоит на месте).
  const resize = (e: React.PointerEvent<HTMLDivElement>) => {
    const invoke = tauriInvoke();
    if (e.button !== 0 || !invoke) return;
    e.preventDefault();
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    const from = { x: e.clientX, y: e.clientY, w: innerWidth, h: innerHeight };
    let frame = 0;
    const move = (m: PointerEvent) => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        void invoke('companion_resize', { width: from.w + m.clientX - from.x, height: from.h + m.clientY - from.y }).catch(() => undefined);
      });
    };
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };

  const act = (a: 'top' | 'close') =>
    void desktopWindow(a)
      .then((r) => r && setWin(r))
      .catch(() => undefined);

  return (
    <div
      ref={root}
      className="desk-companion"
    >
      {model && s ? (
        <Suspense fallback={null}>
          <LazyCompanion
            mode="full"
            onMode={() => undefined}
            model={model}
            background={NO_BG}
            uploadedMotions={s.uploadedMotions}
            love={s.affection}
            levels={s.motionLevels}
            log={NO_LOG}
            voice={voiceConfig(s)}
            touchLive={{ on: initiativeConfig(s).live }}
            onStage={(x) => {
              stage.current = x;
            }}
          />
        </Suspense>
      ) : (
        <div
          className="desk-companion-off"
          data-hit
        >
          {settings.error ?? (s ? 'Компаньон выключен или модели нет — включите его в настройках панели («Вид» → «Компаньон»).' : 'Загружаю…')}
        </div>
      )}
      <div
        className="desk-companion-bar"
        data-hit
      >
        <button
          className="icon-btn desk-companion-grip"
          onPointerDown={drag}
          title="Перетащить (или долгое нажатие на модель)"
          aria-label="Перетащить окно компаньона"
        >
          ⠿
        </button>
        {model && (
          <button
            className={`icon-btn${chat ? ' on' : ''}`}
            onClick={() => setChat(!chat)}
            aria-pressed={chat}
            title="Написать компаньону (свой разговор, без чата куратора)"
            aria-label="Чат с компаньоном"
          >
            💬
          </button>
        )}
        <button
          className={`icon-btn${win.onTop ? ' on' : ''}`}
          onClick={() => act('top')}
          aria-pressed={win.onTop}
          title={win.onTop ? 'Поверх окон: включено' : 'Поверх окон: выключено'}
          aria-label="Поверх окон"
        >
          📌
        </button>
        <button
          className="icon-btn"
          onClick={() => act('close')}
          title="Вернуть в панель"
          aria-label="Вернуть компаньона в панель"
        >
          ⤓
        </button>
      </div>
      {chat && model && <DesktopChat onClose={() => setChat(false)} />}
      <div
        className="desk-companion-resize"
        data-hit
        onPointerDown={resize}
        title="Размер окна"
        aria-hidden
      />
    </div>
  );
}
