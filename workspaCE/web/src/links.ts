// Ссылки в панели: внешние — в системном браузере (окно Tauri) или в новой вкладке (браузер,
// телефон), внутренние `#/…` — в панели, локальные пути — в файловом менеджере только на ПК.
// Чистые функции (тест: links.test.ts) и один обработчик щелчков на всё приложение.

export type LinkKind =
  /** `#/p/…` — маршрут панели. */
  | 'internal'
  /** http(s), mailto, obsidian, vscode — открыть снаружи. */
  | 'external'
  /** Файл ПК: `file://…`, `/home/…`, `~/…`. */
  | 'local'
  /** Свой сервер: `/api/…` (вложения, картинки) — отдельное окно или вкладка. */
  | 'resource'
  /** Не ссылка (пусто, `javascript:`, относительный путь без папки). */
  | 'none';

export interface LinkInfo {
  kind: LinkKind;
  /** Для external и resource — адрес, для local — абсолютный путь. */
  url?: string;
}

const EXTERNAL = /^(https?|mailto|obsidian|vscode):/i;
/** Пути своего сервера: всё остальное без схемы — путь на диске, а не страница панели (у неё маршруты `#/…`). */
const SERVER_PATHS = /^\/(api|relay|mcp|assets|sw\.js|manifest|icons?|favicon)(\/|\.|$)/i;

export function classifyHref(href: string | null | undefined): LinkInfo {
  const h = (href ?? '').trim();
  if (!h) return { kind: 'none' };
  if (h.startsWith('#')) return { kind: 'internal' };
  if (EXTERNAL.test(h)) return { kind: 'external', url: h };
  if (h.startsWith('//')) return { kind: 'external', url: `https:${h}` };
  if (/^file:/i.test(h)) {
    try {
      const u = new URL(h);
      if (u.host && u.host !== 'localhost') return { kind: 'none' };
      return { kind: 'local', url: decodeURIComponent(u.pathname) };
    } catch {
      return { kind: 'none' };
    }
  }
  if (/^[a-z][a-z0-9+.-]*:/i.test(h) && !/^[a-z]:[\\/]/i.test(h)) return { kind: 'none' };
  if (SERVER_PATHS.test(h)) return { kind: 'resource', url: h };
  if (h.startsWith('/') || h.startsWith('~/') || /^[a-z]:[\\/]/i.test(h)) {
    let path = h;
    try {
      path = decodeURIComponent(h);
    } catch {
      // как есть
    }
    return { kind: 'local', url: path.replace(/[?#].*$/, '') };
  }
  return { kind: 'none' };
}

export type LinkAction =
  /** Ничего не делать: браузер сам (маршрут панели, вкладка). */
  | { do: 'default'; newTab?: boolean }
  /** Открыть снаружи командой окна `open_external` (адрес или `file://`). */
  | { do: 'open'; url: string }
  /** Не переходить: ссылка некуда (путь на чужом устройстве, `javascript:`). */
  | { do: 'block' };

/** Что сделать по щелчку: `tauri` — страница в окне S.L.V.S. (есть команда `open_external`). */
export function linkAction(href: string | null | undefined, tauri: boolean): LinkAction {
  const l = classifyHref(href);
  switch (l.kind) {
    case 'internal':
      return { do: 'default' };
    case 'external':
      return tauri ? { do: 'open', url: l.url! } : { do: 'default', newTab: true };
    case 'resource':
      return { do: 'default', newTab: true };
    case 'local':
      return tauri && !l.url!.startsWith('~') ? { do: 'open', url: fileUrl(l.url!) } : { do: 'block' };
    default:
      return { do: 'block' };
  }
}

/** Ссылку стоит рисовать ссылкой (иначе — текстом): локальный путь — только в окне на ПК. */
export function linkUsable(href: string | null | undefined, tauri: boolean): boolean {
  return linkAction(href, tauri).do !== 'block';
}

export function fileUrl(path: string): string {
  const p = path.replace(/\\/g, '/');
  return `file://${p.startsWith('/') ? '' : '/'}${p.split('/').map(encodeURIComponent).join('/')}`;
}

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

/** Команда окна Tauri (страница панели в S.L.V.S.), в браузере — `null`. */
export function tauriInvoke(w: unknown = typeof window === 'undefined' ? undefined : window): Invoke | null {
  const internals = (w as { __TAURI_INTERNALS__?: { invoke?: Invoke } } | undefined)?.__TAURI_INTERNALS__;
  return typeof internals?.invoke === 'function' ? (cmd, args) => internals.invoke!(cmd, args) : null;
}

/**
 * Щелчок по ссылке где угодно в панели (чаты, markdown, вывод инструментов, план, доска). В окне
 * Tauri обычная ссылка уводила бы само окно или терялась — внешняя открывается в системном
 * браузере. В браузере — новая вкладка с `noopener`; маршруты `#/…` — как обычно.
 */
export function handleLinkClick(ev: MouseEvent, invoke: Invoke | null, openTab: (url: string) => void = (u) => void window.open(u, '_blank', 'noopener,noreferrer')): void {
  if (ev.defaultPrevented || ev.button !== 0) return;
  const a = (ev.target as Element | null)?.closest?.('a[href]') as HTMLAnchorElement | null;
  if (!a || a.hasAttribute('download')) return;
  const href = a.getAttribute('href');
  const act = linkAction(href, invoke !== null);
  if (act.do === 'default') {
    if (act.newTab && !a.target) {
      a.target = '_blank';
      a.rel = 'noopener noreferrer';
    }
    return;
  }
  ev.preventDefault();
  if (act.do === 'open' && invoke) {
    invoke('open_external', { url: act.url }).catch(() => {
      if (!act.url.startsWith('file:')) openTab(act.url);
    });
  }
}

export function installLinkHandler(target: Document = document): void {
  target.addEventListener('click', (ev) => handleLinkClick(ev, tauriInvoke()));
}
