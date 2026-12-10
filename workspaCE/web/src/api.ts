import { useCallback, useEffect, useRef, useState } from 'react';
import type { DeskEvent } from '../../shared/types.ts';
import { refreshesProjects } from './projectsEvents.ts';
import { t, useLang } from './i18n/index.ts';

export async function api<T>(url: string, init: { method?: string; json?: unknown } = {}): Promise<T> {
  return (await request<T>(url, init)).data;
}

/** Ответ сервера: разобранный JSON и сырой текст (по нему useApi узнаёт «тот же ответ»). */
interface Reply<T> {
  data: T;
  raw: string;
}

async function request<T>(url: string, init: { method?: string; json?: unknown } = {}): Promise<Reply<T>> {
  const method = init.method ?? (init.json !== undefined ? 'POST' : 'GET');
  let res: Response;
  try {
    res = await fetch(url, {
      method,
      headers: init.json !== undefined ? { 'content-type': 'application/json' } : undefined,
      body: init.json !== undefined ? JSON.stringify(init.json) : undefined,
    });
  } catch (e) {
    // WebKit пишет только «Load failed», Chromium — «Failed to fetch»: ответа не было совсем
    // (сервер оборвал соединение или недоступен). Говорим, какой запрос и что делать.
    const path = url.split('?')[0];
    throw new Error(t('setup.api.noReply', { method, path, error: errorText(e) }));
  }
  const raw = await res.text().catch(() => '');
  let data: (T & { error?: string }) | null = null;
  try {
    data = raw ? (JSON.parse(raw) as T & { error?: string }) : null;
  } catch {
    data = null;
  }
  // Телефон без привязки (или отозванный): App покажет экран ввода кода.
  if (res.status === 401) window.dispatchEvent(new Event('desk:unpaired'));
  if (!res.ok) throw new Error(data?.error ?? (raw.trim().slice(0, 300) || `HTTP ${res.status}`));
  return { data: data as T, raw };
}

/**
 * GET в пути по url: одинаковые запросы, пришедшие пока первый не ответил (две карточки на одном тике,
 * значок и баннер), ждут его ответа, а не идут на сервер (и в Redmine) ещё раз. Запрос, начатый до
 * последнего события сервера (`/api/events`), не подхватывается: его ответ мог уйти до изменения, о
 * котором событие (два тега куратора подряд — второй не терялся).
 */
const inflight = new Map<string, { p: Promise<Reply<unknown>>; epoch: number }>();
let epoch = 0;

/** Пришло событие сервера: запросы в пути считаются устаревшими для новых подписчиков. */
export function deskEventSeen() {
  epoch++;
}

export function getShared<T>(url: string): Promise<Reply<T>> {
  const cur = inflight.get(url);
  if (cur && cur.epoch === epoch) return cur.p as Promise<Reply<T>>;
  const entry = {
    p: request<T>(url).finally(() => {
      if (inflight.get(url) === entry) inflight.delete(url);
    }) as Promise<Reply<unknown>>,
    epoch,
  };
  inflight.set(url, entry);
  return entry.p as Promise<Reply<T>>;
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

interface ApiState<T> {
  url: string | null;
  data: T | null;
  error: string | null;
  loading: boolean;
}

/**
 * Последние ответы по url (в памяти вкладки): при возврате к проекту или странице данные видны
 * сразу, а свежие подтягиваются следом.
 */
const RECENT_MAX = 40;
const recent = new Map<string, unknown>();

function remember(url: string, data: unknown) {
  recent.delete(url);
  recent.set(url, data);
  while (recent.size > RECENT_MAX) recent.delete(recent.keys().next().value as string);
}

/** GET-запрос с перезагрузкой при смене url или tick. Старые ответы не перетирают новые. */
export function useApi<T>(url: string | null, tick = 0) {
  const [state, setState] = useState<ApiState<T>>({ url, data: url ? ((recent.get(url) as T | undefined) ?? null) : null, error: null, loading: Boolean(url) });
  const requestId = useRef(0);
  // Сервер отдаёт часть текстов на языке панели: при смене языка — перечитать.
  const lang = useLang();
  const lastRaw = useRef<{ url: string | null; raw: string }>({ url: null, raw: '' });

  const load = useCallback(
    async (fresh = false) => {
      if (!url) return;
      const id = ++requestId.current;
      setState((s) => (s.url === url ? { ...s, loading: true } : { url, data: (recent.get(url) as T | undefined) ?? null, error: null, loading: true }));
      try {
        const sep = url.includes('?') ? '&' : '?';
        const { data, raw } = await getShared<T>(fresh ? `${url}${sep}fresh=1` : url);
        if (id !== requestId.current) return;
        // Тот же ответ, что был, — оставляем прежний объект: списки и карточки не перерисовываются зря.
        const same = lastRaw.current.url === url && lastRaw.current.raw === raw;
        lastRaw.current = { url, raw };
        remember(url, data);
        setState((s) => (same && s.url === url && s.data !== null ? { ...s, error: null, loading: false } : { url, data, error: null, loading: false }));
      } catch (error) {
        if (id === requestId.current) setState((s) => ({ ...s, url, error: errorText(error), loading: false }));
      }
    },
    [url],
  );

  useEffect(() => {
    if (url) void load();
    else setState({ url: null, data: null, error: null, loading: false });
  }, [load, url, tick, lang]);

  // Пока грузится новый url, не показываем данные от старого (а прошлый ответ этого url — да).
  const current = state.url === url ? state : { url, data: url ? ((recent.get(url) as T | undefined) ?? null) : null, error: null, loading: Boolean(url) };
  return { data: current.data, error: current.error, loading: current.loading, reload: load };
}

/** Один поток /api/events на вкладку: каждый EventSource держит своё соединение, а браузер даёт
 * на хост по HTTP/1.1 только 6 — при семи подписчиках запросы панели вставали в очередь. */
const deskListeners = new Set<(event: DeskEvent) => void>();
let deskSource: EventSource | null = null;

let deskRetry: ReturnType<typeof setTimeout> | undefined;

function openDesk(lost: boolean) {
  const source = new EventSource('/api/events');
  deskSource = source;
  // После обрыва пропущенные события не повторяются: при переподключении — «сессии изменились»,
  // чтобы панели перечитали чаты (и сессию куратора).
  source.onerror = () => {
    lost = true;
    // Ответ не 200 (прокси, перезапуск): EventSource сдался — подключиться заново самим.
    if (source.readyState === EventSource.CLOSED && deskSource === source) {
      deskSource = null;
      clearTimeout(deskRetry);
      deskRetry = setTimeout(() => {
        if (!deskSource && deskListeners.size) openDesk(true);
      }, 3000);
    }
  };
  source.onopen = () => {
    if (!lost) return;
    lost = false;
    deskEventSeen();
    for (const l of [...deskListeners]) l({ type: 'sessions-changed' });
  };
  source.onmessage = (e) => {
    let event: DeskEvent;
    try {
      event = JSON.parse(e.data as string) as DeskEvent;
    } catch {
      return; // пинги и мусор пропускаем
    }
    deskEventSeen();
    for (const l of [...deskListeners]) l(event);
  };
}

export function subscribeDesk(listener: (event: DeskEvent) => void): () => void {
  deskListeners.add(listener);
  if (!deskSource) openDesk(false);
  return () => {
    deskListeners.delete(listener);
    if (deskListeners.size === 0 && deskSource) {
      deskSource.close();
      deskSource = null;
      clearTimeout(deskRetry);
    }
  };
}

/** Глобальные события сервера (/api/events). */
export function useDeskEvents(onEvent: (event: DeskEvent) => void) {
  const handler = useRef(onEvent);
  handler.current = onEvent;
  useEffect(() => subscribeDesk((e) => handler.current(e)), []);
}

/** Счётчик, который растёт на каждое `projects-changed`: передать в `useApi` всего, что зависит от
 * списка проектов (переключатель, доска, настройки), — новый проект виден без F5. */
export function useProjectsTick(): number {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (refreshesProjects(e)) setTick((t) => t + 1);
  });
  return tick;
}

export function useLocalStorage<T>(key: string, initial: T): [T, (value: T) => void] {
  const [value, setValue] = useState<T>(() => {
    try {
      const raw = localStorage.getItem(key);
      return raw === null ? initial : (JSON.parse(raw) as T);
    } catch {
      return initial;
    }
  });
  const update = useCallback(
    (next: T) => {
      setValue(next);
      try {
        localStorage.setItem(key, JSON.stringify(next));
      } catch {
        // приватный режим — живём без сохранения
      }
    },
    [key],
  );
  return [value, update];
}
