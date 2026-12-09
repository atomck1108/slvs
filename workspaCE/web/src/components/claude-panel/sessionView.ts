import type { ChatItem, SessionEvent, SessionState, ChatItemsPage } from '../../../../shared/types.ts';

export interface View {
  /** Сессия, к которой относится лента. */
  sid: string | null;
  state: SessionState | null;
  items: ChatItem[];
  gone: boolean;
  /** Сколько элементов ленты раньше items ещё на сервере (снимок присылает только хвост). */
  older: number;
  /** Когда пришло последнее событие модели (не своё сообщение и не смена статуса), мс. */
  lastEventAt?: number;
}

export const EMPTY_VIEW: View = { sid: null, state: null, items: [], gone: false, older: 0 };

export type Action =
  | SessionEvent
  | { type: 'restore'; view: View }
  | { type: 'gone' }
  | { type: 'batch'; events: SessionEvent[] }
  | { type: 'prepend'; page: ChatItemsPage };

export function reduce(view: View, action: Action): View {
  switch (action.type) {
    case 'batch':
      return action.events.reduce(reduceEvent, view);
    case 'restore':
      return action.view;
    case 'gone':
      return { ...view, gone: true };
    case 'prepend': {
      const have = new Set(view.items.map((i) => i.id));
      const items = action.page.items.filter((i) => !have.has(i.id));
      return { ...view, items: [...items, ...view.items], older: action.page.older };
    }
    default:
      return reduceEvent(view, action);
  }
}

/** Равенство JSON-значений по полям: первое расхождение (обычно `text` или `ts`) — сразу ответ, без сериализации обеих сторон. */
export function sameJson(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (!sameJson(a[i], b[i])) return false;
    return true;
  }
  if (Array.isArray(b)) return false;
  const ra = a as Record<string, unknown>;
  const rb = b as Record<string, unknown>;
  // undefined-поля JSON не пишет: { x: undefined } и {} — одно и то же.
  let na = 0;
  for (const k in ra) {
    if (ra[k] === undefined) continue;
    na++;
    if (!sameJson(ra[k], rb[k])) return false;
  }
  let nb = 0;
  for (const k in rb) if (rb[k] !== undefined) nb++;
  return na === nb;
}

/** Снимок поверх того, что уже показано (из кэша): совпавшие элементы остаются теми же объектами — memo не рисует их заново. */
export function mergeSnapshot(view: View, state: SessionState, items: ChatItem[], older: number): View {
  const sid = view.sid;
  if (!view.items.length || !items.length) return { sid, state, items, gone: false, older };
  const prev = new Map(view.items.map((i) => [i.id, i]));
  const same = (a: ChatItem | undefined, b: ChatItem) => a !== undefined && sameJson(a, b);
  const tail = items.map((i) => {
    const old = prev.get(i.id);
    return same(old, i) ? (old as ChatItem) : i;
  });
  // Раньше уже догружали старое — оставляем его над хвостом снимка.
  const at = older ? view.items.findIndex((i) => i.id === items[0].id) : -1;
  if (at > 0) return { sid, state, items: [...view.items.slice(0, at), ...tail], gone: false, older: view.older };
  return { sid, state, items: tail, gone: false, older };
}

export function reduceEvent(view: View, action: SessionEvent): View {
  switch (action.type) {
    case 'snapshot':
      return mergeSnapshot(view, action.state, action.items, action.older ?? 0);
    case 'state':
      return { ...view, state: action.state };
    case 'removed':
      return { ...view, items: view.items.filter((i) => i.id !== action.id) };
    case 'activity':
      return { ...view, lastEventAt: Date.now() };
    case 'item': {
      const i = view.items.findLastIndex((it) => it.id === action.item.id);
      // Обновление элемента, который раньше хвоста и ещё не догружен: возьмётся с сервера при прокрутке.
      if (i === -1 && view.older > 0 && view.items.length && action.item.ts < view.items[0].ts) return view;
      const next = i === -1 ? liveCap({ ...view, items: [...view.items, action.item] }) : { ...view, items: view.items.with(i, action.item) };
      return action.item.kind === 'user' ? next : { ...next, lastEventAt: Date.now() };
    }
    case 'delta': {
      const i = view.items.findLastIndex((it) => it.id === action.id);
      const item = view.items[i];
      if (!item || item.kind !== 'assistant') return view;
      return { ...view, items: view.items.with(i, { ...item, text: item.text + action.text }), lastEventAt: Date.now() };
    }
    default:
      return view;
  }
}

/**
 * Последние открытые ленты: при возврате к чату он показывается сразу из памяти, а снимок с сервера
 * потом только досверяет. Хвост ленты, без догруженного старого сверх снимка — память не растёт.
 */
const VIEW_CACHE_SIZE = 8;
export const viewCache = new Map<string, View>();

export function cacheView(id: string, view: View) {
  viewCache.delete(id);
  viewCache.set(id, view);
  while (viewCache.size > VIEW_CACHE_SIZE) viewCache.delete(viewCache.keys().next().value as string);
}

/** Сколько старых элементов догружать за раз и сколько держать в кэше ленты. */
export const OLDER_PAGE = 100;
export const SNAPSHOT_KEEP = 200;

/**
 * Открытая лента долгой сессии (куратор живёт сутками): элементы только дописываются, и вкладка
 * держала бы в памяти весь разговор. Сверх `LIVE_MAX` верх срезается до `LIVE_KEEP` (с запасом —
 * не на каждый новый элемент) и считается «ещё на сервере»: прокрутка вверх догрузит его снова.
 */
export const LIVE_MAX = 600;
export const LIVE_KEEP = 400;

export function liveCap(view: View): View {
  if (view.items.length <= LIVE_MAX) return view;
  const extra = view.items.length - LIVE_KEEP;
  return { ...view, items: view.items.slice(extra), older: view.older + extra };
}

/** Что положить в кэш: хвост ленты не длиннее SNAPSHOT_KEEP, обрезанное сверху считается «ещё на сервере». */
export function cacheTail(view: View): View {
  const extra = Math.max(0, view.items.length - SNAPSHOT_KEEP);
  return extra ? { ...view, items: view.items.slice(extra), older: view.older + extra } : view;
}
