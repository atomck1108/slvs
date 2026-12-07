// Компаньон на рабочем столе (окно `companion` приложения S.L.V.S., `companion_window.rs`).
//
// Окно показывает только аватар. Реплики, эмоции, движения и «занята» ему пересылает панель через
// `BroadcastChannel` (окна одного приложения — один источник, общий `localStorage`): панель считает
// теги ответов куратора, реакции доски и инициативу, как и раньше, а окно их только играет. Голос
// не двоится: реплику `[say]` берёт одна страница (`claimSay` в `voice.ts`).
// Окно раз в секунду говорит «я открыто» — панель тогда может спрятать своего компаньона.

import { useEffect, useState, useSyncExternalStore } from 'react';

import { tauriInvoke } from '../links.ts';
import { companion, type CompanionCommand } from './bus.ts';
import type { Reaction } from './reactions.ts';

export const CHANNEL = 'slvs-companion';
/** Как часто окно напоминает о себе и сколько панель ему верит (мс). */
export const HELLO_EVERY = 1000;
export const HELLO_TTL = 3500;
/** Реплики касаний — свои у каждой страницы (касались панели — окно не вздрагивает). */
const TOUCH_SAY = 'touch:';

export type DesktopMsg =
  | { type: 'cue'; cue: Reaction }
  | { type: 'busy'; busy: boolean }
  | { type: 'stop' }
  | { type: 'hello' }
  | { type: 'bye' };

type Port = Pick<BroadcastChannel, 'postMessage' | 'close'> & { onmessage: ((e: MessageEvent) => void) | null };

function channel(): Port | null {
  return typeof BroadcastChannel === 'undefined' ? null : new BroadcastChannel(CHANNEL);
}

/** Страница — окно компаньона на рабочем столе (`/?companion=desktop`). */
export function isDesktopPage(search = typeof location === 'undefined' ? '' : location.search): boolean {
  return new URLSearchParams(search).get('companion') === 'desktop';
}

/** Команда шины панели → сообщение окну (звук и рот по громкости не пересылаются: окно говорит само). */
export function relayable(cmd: CompanionCommand): DesktopMsg | null {
  switch (cmd.type) {
    case 'cue':
      return cmd.cue.sayId?.startsWith(TOUCH_SAY) ? null : { type: 'cue', cue: cmd.cue };
    case 'busy':
      return { type: 'busy', busy: cmd.busy };
    case 'stop-speaking':
      return { type: 'stop' };
    default:
      return null;
  }
}

/**
 * Панель: шина компаньона → окно на рабочем столе. На «я открыто» отвечает текущим «занята»
 * (окно открыли посреди работы агентов).
 */
export function startRelay(bus = companion, open: () => Port | null = channel): () => void {
  const port = open();
  if (!port) return () => {};
  let fresh = true;
  port.onmessage = (e) => {
    const m = e.data as DesktopMsg;
    if (m?.type === 'hello' && fresh) {
      fresh = false;
      port.postMessage({ type: 'busy', busy: bus.busy } satisfies DesktopMsg);
    }
    if (m?.type === 'bye') fresh = true;
  };
  const off = bus.subscribe((cmd) => {
    const m = relayable(cmd);
    if (m) port.postMessage(m);
  });
  return () => {
    off();
    port.close();
  };
}

/** Окно: сообщение панели → своя шина компаньона. */
export function applyMsg(m: DesktopMsg, bus = companion) {
  if (m.type === 'cue') bus.cue(m.cue);
  else if (m.type === 'busy') bus.setBusy(m.busy);
  else if (m.type === 'stop') bus.stopSpeaking();
}

/** Окно: слушать панель и напоминать о себе, пока открыто. */
export function startDesktopReceiver(bus = companion, open: () => Port | null = channel): () => void {
  const port = open();
  if (!port) return () => {};
  port.onmessage = (e) => applyMsg(e.data as DesktopMsg, bus);
  const hello = () => port.postMessage({ type: 'hello' } satisfies DesktopMsg);
  hello();
  const t = setInterval(hello, HELLO_EVERY);
  const bye = () => port.postMessage({ type: 'bye' } satisfies DesktopMsg);
  addEventListener('pagehide', bye);
  return () => {
    clearInterval(t);
    removeEventListener('pagehide', bye);
    bye();
    port.close();
  };
}

// ---------- «окно открыто» в панели ----------

/** Последнее «я открыто» от окна; «пока» — 0. */
export function nextHello(last: number, m: DesktopMsg | undefined, now: number): number {
  if (m?.type === 'hello') return now;
  if (m?.type === 'bye') return 0;
  return last;
}

export function desktopOpen(last: number, now: number): boolean {
  return last > 0 && now - last < HELLO_TTL;
}

/** Панель: окно компаньона на рабочем столе сейчас открыто (по «я открыто» не старше HELLO_TTL). */
export function useDesktopOpen(): boolean {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const port = channel();
    if (!port) return;
    let last = 0;
    const check = () => setOpen(desktopOpen(last, Date.now()));
    port.onmessage = (e) => {
      last = nextHello(last, e.data as DesktopMsg, Date.now());
      check();
    };
    const t = setInterval(check, HELLO_EVERY);
    return () => {
      clearInterval(t);
      port.close();
    };
  }, []);
  return open;
}

// ---------- настройка «прятать в панели» ----------

const HIDE_KEY = 'desk.companion.desktop.hidePanel';
const HIDE_EVENT = 'desk-companion-hide';

function readHide(): boolean {
  try {
    return localStorage.getItem(HIDE_KEY) !== 'false';
  } catch {
    return true;
  }
}

function subscribeHide(cb: () => void) {
  addEventListener(HIDE_EVENT, cb);
  addEventListener('storage', cb);
  return () => {
    removeEventListener(HIDE_EVENT, cb);
    removeEventListener('storage', cb);
  };
}

/** Прятать компаньона в панели, пока он на рабочем столе (по умолчанию — да). */
export function useHidePanel(): [boolean, (v: boolean) => void] {
  const v = useSyncExternalStore(subscribeHide, readHide, () => true);
  const set = (next: boolean) => {
    try {
      localStorage.setItem(HIDE_KEY, String(next));
    } catch {
      // приватный режим — до перезагрузки
    }
    dispatchEvent(new Event(HIDE_EVENT));
  };
  return [v, set];
}

// ---------- команды окна (Tauri) ----------

export type DesktopState = { open: boolean; onTop: boolean };

/** В приложении S.L.V.S. (не в браузере) окно компаньона можно вынести на рабочий стол. */
export function canDesktop(): boolean {
  return tauriInvoke() !== null;
}

/** `open` | `close` | `toggle` | `top` | `state`; в браузере — `null`. */
export async function desktopWindow(action: 'open' | 'close' | 'toggle' | 'top' | 'state'): Promise<DesktopState | null> {
  const invoke = tauriInvoke();
  if (!invoke) return null;
  return (await invoke('companion_window', { action })) as DesktopState;
}

export type Rect = { x: number; y: number; w: number; h: number };

/** Прямоугольник с полями (px) — по краю модели клик ещё её. */
export function pad(r: Rect, by: number): Rect {
  return { x: r.x - by, y: r.y - by, w: r.w + 2 * by, h: r.h + 2 * by };
}

/** Прямоугольники для формы ввода окна: целые px, без пустых; `[x, y, w, h]`. */
export function hitRects(rects: readonly (Rect | null | undefined)[]): [number, number, number, number][] {
  return rects
    .filter((r): r is Rect => !!r && r.w >= 1 && r.h >= 1 && [r.x, r.y, r.w, r.h].every(Number.isFinite))
    .map((r) => [Math.floor(r.x), Math.floor(r.y), Math.ceil(r.w), Math.ceil(r.h)]);
}

export function sameRects(a: readonly number[][], b: readonly number[][]): boolean {
  return a.length === b.length && a.every((r, i) => r.every((v, j) => Math.abs(v - b[i][j]) < 4));
}

// ---------- мини-чат (окно на рабочем столе ↔ `/api/companion/chat`) ----------

/** `model` — модель, которая ответила (у строк компаньона). */
export type ChatLine = { role: 'owner' | 'avatar'; text: string; ts: string; model?: string };

/** Модель последнего ответа компаньона — коротко, без маршрута (`bothub/glm-4.5-air` → `glm-4.5-air`). */
export function lastModel(items: readonly ChatLine[]): string {
  const m = [...items].reverse().find((l) => l.role === 'avatar' && l.model)?.model ?? '';
  return m.split('/').pop() ?? '';
}

const CHAT_KEY = 'desk.companion.desktop.chat';
/** Мини-чат у аватара в самой панели (телефон и ПК): по умолчанию закрыт — лента куратора свободна. */
export const PANEL_CHAT_KEY = 'desk.companion.panel.chat';

/** Мини-чат в окне открыт (по умолчанию — да; закрыли — окно помнит). Панель — свой ключ, по умолчанию закрыт. */
export function readChatOpen(
  store: Pick<Storage, 'getItem'> | null = typeof localStorage === 'undefined' ? null : localStorage,
  key = CHAT_KEY,
  fallback = true,
): boolean {
  try {
    const v = store?.getItem(key);
    return v === 'true' || v === 'false' ? v === 'true' : fallback;
  } catch {
    return fallback;
  }
}

export function saveChatOpen(open: boolean, store: Pick<Storage, 'setItem'> | null = typeof localStorage === 'undefined' ? null : localStorage, key = CHAT_KEY) {
  try {
    store?.setItem(key, String(open));
  } catch {
    // приватный режим — до перезагрузки
  }
}

/**
 * На сколько px поднять мини-чат, прижатый к низу (`bottom` — его нижний край в координатах окна),
 * чтобы экранная клавиатура его не закрыла. Где браузер сам ужимает страницу под клавиатуру
 * (`interactive-widget=resizes-content`, Chrome на Android) — 0; Safari на iPhone только сдвигает
 * видимую область (`visualViewport`), тут и нужен подъём.
 */
export function keyboardLift(bottom: number, vv: { height: number; offsetTop: number } | null | undefined): number {
  if (!vv || !Number.isFinite(bottom)) return 0;
  return Math.max(0, Math.ceil(bottom - (vv.offsetTop + vv.height)));
}

/** Ответ компаньона в мини-чате → реплика аватара: эмоция и движение из тегов, облачко и голос — текст. */
export function replyCue(line: ChatLine, parse: (t: string) => { text: string; cues: Reaction[] }): Reaction {
  const { text, cues } = parse(line.text);
  const said = cues.map((c) => c.say).filter(Boolean).join(' ');
  const plain = [said, text.replace(/\s+/g, ' ').trim()].filter(Boolean).join(' ').slice(0, 400);
  const turn = cues.find((c) => c.turn)?.turn;
  return {
    emotion: cues.find((c) => c.emotion)?.emotion,
    motion: cues.find((c) => c.motion)?.motion,
    fromTag: true,
    ...(turn ? { turn } : {}),
    ...(plain ? { say: plain, sayId: `chat:${line.ts}` } : {}),
  };
}

/** Проект для стиля и фактов мини-чата: последний открытый в панели (сервер проверит сам). */
export function chatProject(): string {
  try {
    const p = localStorage.getItem('desk.lastProject') ?? '';
    return p.startsWith('_') ? '' : p;
  } catch {
    return '';
  }
}
