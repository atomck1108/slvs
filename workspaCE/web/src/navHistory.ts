// Переходы назад внутри панели на телефоне: полный экран прячет кнопки браузера и Android, поэтому
// каждая запись истории помнит глубину панели (`history.state.desk.depth`, 0 — первая запись),
// а открытый чат — отдельная запись (`desk.chat`), чтобы «назад» закрывал чат, а не выводил из панели.
// На первой странице установленного приложения под ногами лежит запасная копия-упор: «назад» снимает
// её и остаётся на месте, поэтому системная кнопка листает панель, а не выходит из полного экрана.
// Чистые функции (тест: navHistory.test.ts).
import { CHAT_FIELD, chatEntryOf, withChatEntry, type ChatEntry } from './taskChat.ts';

export interface DeskNav {
  /** Сколько шагов назад есть внутри панели. */
  depth: number;
  /** Запись открытого чата: «назад» её снимает и чат закрывается. */
  chat?: true;
  /** Запись чата: глубина страницы под стопкой чатов (закрыть чат — вернуться на неё). */
  base?: number;
}

/** Глубина панели в записи истории; чужая, битая или пустая запись — 0. */
export function depthOf(state: unknown): number {
  const desk = (state as { desk?: { depth?: unknown } } | null | undefined)?.desk;
  const d = desk?.depth;
  return typeof d === 'number' && Number.isFinite(d) && d > 0 ? Math.floor(d) : 0;
}

/** Открыт ли чат в записи истории (запись, снятая «назад», его закрывает). */
export function isChatEntry(state: unknown): boolean {
  return (state as { desk?: { chat?: unknown } } | null | undefined)?.desk?.chat === true;
}

/** Приложение запущено установленным и без браузерных кнопок (`display-mode` из манифеста). */
export function isInstalledDisplay(matches: (query: string) => boolean): boolean {
  return matches('(display-mode: fullscreen)') || matches('(display-mode: standalone)');
}

/** Нужен ли новый упор истории: «назад» дошёл до первой страницы, ниже записей панели нет. */
export function needsFloor(state: unknown, installed: boolean): boolean {
  return installed && depthOf(state) === 0;
}

/** Запись истории с глубиной и, для открытого чата, отметкой чата; чужие поля записи не теряются. */
export function navState(state: unknown, nav: DeskNav): Record<string, unknown> {
  return { ...(state && typeof state === 'object' ? (state as Record<string, unknown>) : {}), desk: nav };
}

// Чаты на телефоне. Каждое переключение чата (ссылка «#12», карточка, «Чат», «Куратор», уведомление) —
// своя запись: `desk.chat`, какой чат открыт (`slvsChat`, `taskChat.ts`) и `desk.base` — глубина
// страницы под этой стопкой чатов. «Назад» (системная и «←») снимает одну запись: под ней прежний
// чат — он и открывается (без новой записи), под ней страница — чат закрывается. Записи страниц
// чата не несут: иначе копия записи (упор, переход по ссылке) снова открывала бы старый чат.

/** Запись страницы: глубина, без отметки и описания чата; чужие поля записи сохраняются. */
export function pageNavState(state: unknown, depth: number): Record<string, unknown> {
  const rest = { ...(state && typeof state === 'object' ? (state as Record<string, unknown>) : {}) };
  delete rest[CHAT_FIELD];
  return { ...rest, desk: { depth } };
}

/** Глубина страницы под стопкой чатов записи; у записи страницы — её собственная глубина. */
export function chatBaseOf(state: unknown): number {
  const depth = depthOf(state);
  if (!isChatEntry(state)) return depth;
  const b = (state as { desk?: { base?: unknown } }).desk?.base;
  return typeof b === 'number' && Number.isFinite(b) && b >= 0 && b < depth ? Math.floor(b) : Math.max(0, depth - 1);
}

/** Новая запись чата поверх текущей записи `state`: глубина +1, основание — страница под стопкой. */
export function chatNavState(state: unknown, entry: ChatEntry | null): Record<string, unknown> {
  const depth = depthOf(state) + 1;
  const nav = { depth, chat: true as const, base: chatBaseOf(state) };
  const rest = { ...(state && typeof state === 'object' ? (state as Record<string, unknown>) : {}) };
  delete rest[CHAT_FIELD];
  return entry ? withChatEntry({ ...rest, desk: nav }, entry) : { ...rest, desk: nav };
}

/** Сколько шагов назад до страницы под стопкой чатов (закрыть чат совсем); на записи страницы — 0. */
export function stepsToPage(state: unknown): number {
  return isChatEntry(state) ? Math.max(1, depthOf(state) - chatBaseOf(state)) : 0;
}

/** Тот же ли чат: тогда повторное открытие не плодит запись. */
export function sameChat(a: ChatEntry | null, b: ChatEntry | null): boolean {
  if (!a || !b) return false;
  return a.project === b.project && a.page === b.page && a.key === b.key && (a.session ?? null) === (b.session ?? null);
}

export type PopAction =
  /** Чужая запись (переход по ссылке-якорю) — её оформит hashchange. */
  | { kind: 'foreign' }
  /** Запись страницы: чат закрыть; `floor` — подложить упор установленному приложению. */
  | { kind: 'page'; depth: number; floor: boolean }
  /** Запись чата: открыть этот чат (`entry: null` — запись без описания, чат какой был). */
  | { kind: 'chat'; depth: number; entry: ChatEntry | null };

/** Что делать на «назад»/«вперёд» телефона с пришедшей записью. */
export function popAction(state: unknown, installed: boolean): PopAction {
  if (!(state as { desk?: unknown } | null | undefined)?.desk) return { kind: 'foreign' };
  if (isChatEntry(state)) return { kind: 'chat', depth: depthOf(state), entry: chatEntryOf(state) };
  return { kind: 'page', depth: depthOf(state), floor: needsFloor(state, installed) };
}
