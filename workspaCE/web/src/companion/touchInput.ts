// События указателя для касаний аватара: мышь и палец (Pointer Events). Слушаем окно, а не холст:
// в режиме «весь чат» лента лежит поверх аватара — касание засчитывается в пустом месте ленты над
// моделью, а сообщения, кнопки и поля работают как раньше. Палец: вертикальный свайп — прокрутка
// ленты (браузер шлёт `pointercancel`, касания нет), поглаживание — движение поперёк
// (`touch-action: pan-y` в Companion.css).

import { GestureTracker, type Gesture, type TouchZone } from './touch.ts';

export interface TouchBinding {
  canvas: HTMLCanvasElement;
  /** Зона под точкой экрана (луч по модели) или `null` — мимо. */
  pick: (clientX: number, clientY: number) => TouchZone | null;
  /** Касания сейчас принимаются (модель загружена, аватар не свёрнут). */
  active: () => boolean;
  onTouch: (zone: TouchZone, gesture: Gesture) => void;
  /** Идёт поглаживание (зона) или кончилось (`null`). */
  onStroking?: (zone: TouchZone | null) => void;
}

/** Верх ленты над аватаром растворён маской (Companion.css: прозрачно до 18 %, видно с 58 %). */
export const FADED_TOP = 0.35;
const INTERACTIVE = 'button, a, input, textarea, select, label, summary, [role="button"], [contenteditable]';

/**
 * Куда можно нажать, чтобы это было касанием аватара: сам холст, пустое место ленты над ним, текст
 * приветствия пустого чата или растворённый верх ленты (`faded`) — не кнопки и не ссылки. Видимые
 * сообщения ленты — нет: там выделяют текст.
 */
export function touchTarget(target: EventTarget | null, canvas: HTMLElement, faded = false): boolean {
  if (target === canvas) return true;
  if (!(target instanceof Element)) return false;
  if (target.matches('.chat, .chat-wrap, .claude-empty, .companion')) return true;
  if (target.closest(INTERACTIVE)) return false;
  return !!target.closest('.claude-empty') || (faded && !!target.closest('.companion-host-full .chat'));
}

/** Точка в растворённом верху ленты режима «весь чат». */
function inFadedTop(target: EventTarget | null, y: number): boolean {
  const chat = target instanceof Element ? target.closest('.companion-host-full .chat') : null;
  if (!chat) return false;
  const r = chat.getBoundingClientRect();
  return y < r.top + r.height * FADED_TOP;
}

/** Луч по модели не чаще (мс): поглаживание шлёт десятки событий в секунду. */
const PICK_EVERY = 40;
/** Поглаживание соскользнуло с узкой части (рука, плечо) — рядом с прошлым попаданием, px, всё ещё она. */
const STROKE_SLOP = 40;

export function bindTouch(b: TouchBinding): () => void {
  const tracker = new GestureTracker();
  let id: number | null = null;
  let lastPick = { at: 0, zone: null as TouchZone | null };
  let lastHit = { x: 0, y: 0, zone: null as TouchZone | null };
  const inside = (e: PointerEvent) => {
    const r = b.canvas.getBoundingClientRect();
    return r.width > 0 && e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;
  };
  const end = () => {
    id = null;
    b.onStroking?.(null);
  };
  const down = (e: PointerEvent) => {
    if (!e.isPrimary || e.button > 0 || !b.active() || !inside(e) || !touchTarget(e.target, b.canvas, inFadedTop(e.target, e.clientY))) return;
    const zone = b.pick(e.clientX, e.clientY);
    if (!zone) return;
    id = e.pointerId;
    lastPick = { at: e.timeStamp, zone };
    lastHit = { x: e.clientX, y: e.clientY, zone };
    tracker.down(e.clientX, e.clientY, e.timeStamp, zone);
    // Мышь: без выделения текста ленты, пока гладят. Палец — без запрета: прокрутка остаётся.
    if (e.pointerType === 'mouse') e.preventDefault();
  };
  const move = (e: PointerEvent) => {
    if (id !== e.pointerId || !tracker.active) return;
    if (e.timeStamp - lastPick.at >= PICK_EVERY) {
      const hit = inside(e) ? b.pick(e.clientX, e.clientY) : null;
      if (hit) lastHit = { x: e.clientX, y: e.clientY, zone: hit };
      const near = !hit && Math.hypot(e.clientX - lastHit.x, e.clientY - lastHit.y) <= STROKE_SLOP;
      lastPick = { at: e.timeStamp, zone: hit ?? (near ? lastHit.zone : null) };
    }
    const stroke = tracker.move(e.clientX, e.clientY, e.timeStamp, lastPick.zone);
    if (stroke) {
      b.onStroking?.(stroke);
      b.onTouch(stroke, 'stroke');
    }
  };
  const up = (e: PointerEvent) => {
    if (id !== e.pointerId) return;
    const tap = tracker.up(e.timeStamp);
    end();
    if (tap) b.onTouch(tap, 'tap');
  };
  const cancel = (e: PointerEvent) => {
    if (id !== e.pointerId) return;
    tracker.cancel();
    end();
  };
  window.addEventListener('pointerdown', down, true);
  window.addEventListener('pointermove', move, { passive: true });
  window.addEventListener('pointerup', up, true);
  window.addEventListener('pointercancel', cancel, true);
  return () => {
    window.removeEventListener('pointerdown', down, true);
    window.removeEventListener('pointermove', move);
    window.removeEventListener('pointerup', up, true);
    window.removeEventListener('pointercancel', cancel, true);
  };
}
