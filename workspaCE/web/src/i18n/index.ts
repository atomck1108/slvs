/**
 * Language of the panel (ru/en) without dependencies: dictionaries `dict/*.ts`, `t(key, params)`,
 * plural forms by `Intl.PluralRules`, dates and numbers by the current language.
 *
 * The language comes from the server (`GET /api/lang`: setting `ui.lang` or the system locale) and
 * changes live (`lang-changed` event, the switch in Settings → General). Until the server answers —
 * the browser language (ru* → ru, else en); in tests (no `window`) — ru.
 *
 * Rule for code: never call `t()` at module top level (the value would freeze in the language of the
 * first import) — only inside functions and components. A component wrapped in `memo` calls `useLang()`
 * so that it re-renders on a language switch.
 */
import { useSyncExternalStore } from 'react';
import { EN, RU, type Key, type Msg } from './dict/index.ts';

export type Lang = 'ru' | 'en';
export type { Key } from './dict/index.ts';

export function langOf(locale: string | null | undefined): Lang {
  return (locale ?? '').toLowerCase().startsWith('ru') ? 'ru' : 'en';
}

function initial(): Lang {
  if (typeof window === 'undefined' || typeof navigator === 'undefined') return 'ru';
  return langOf(navigator.language);
}

let current: Lang = initial();
const listeners = new Set<() => void>();

export function lang(): Lang {
  return current;
}

/** BCP 47 tag for `Intl` and `toLocaleString`. */
export function locale(l: Lang = current): string {
  return l === 'ru' ? 'ru-RU' : 'en-US';
}

export function setLang(l: Lang) {
  if (l === current) return;
  current = l;
  cache.clear();
  if (typeof document !== 'undefined') document.documentElement.lang = l;
  for (const f of listeners) f();
}

function subscribe(f: () => void) {
  listeners.add(f);
  return () => listeners.delete(f);
}

/** Current language as React state: the component re-renders when it changes. */
export function useLang(): Lang {
  return useSyncExternalStore(subscribe, lang, lang);
}

/** Ask the server for the panel language (before the first render; no answer — keep the browser's). */
export async function loadLang(): Promise<void> {
  try {
    const res = await fetch('/api/lang');
    if (!res.ok) return;
    const v = (await res.json()) as { lang?: string };
    if (v.lang === 'ru' || v.lang === 'en') setLang(v.lang);
  } catch {
    /* server is not reachable yet — browser language stays */
  }
  if (typeof document !== 'undefined') document.documentElement.lang = current;
}

// ---------- messages ----------

export type Params = Record<string, string | number>;

const rules = new Map<Lang, Intl.PluralRules>();
function pluralRules(l: Lang): Intl.PluralRules {
  let r = rules.get(l);
  if (!r) rules.set(l, (r = new Intl.PluralRules(locale(l))));
  return r;
}

/** Plural form for `n`: ru — one/few/many (other for fractions), en — one/other. */
export function pluralForm(l: Lang, n: number): 'one' | 'few' | 'many' | 'other' {
  const f = pluralRules(l).select(n);
  return f === 'one' || f === 'few' || f === 'many' ? f : 'other';
}

function pick(msg: Msg, l: Lang, params: Params | undefined): string {
  if (typeof msg === 'string') return msg;
  const n = Number(params?.n ?? 0);
  const form = pluralForm(l, n);
  return msg[form] ?? msg.other ?? msg.many ?? msg.one;
}

function fill(text: string, params: Params | undefined): string {
  if (!params) return text;
  return text.replace(/\{(\w+)\}/g, (all, name: string) => (name in params ? String(params[name]) : all));
}

/**
 * Text by key in the current language. `{name}` is replaced by `params.name`; plural messages pick the
 * form by `params.n`. Missing in the language — the other language, then the key itself.
 */
export function t(key: Key, params?: Params): string {
  const msg = (current === 'en' ? EN[key] : RU[key]) ?? RU[key] ?? EN[key];
  if (msg === undefined) return key;
  return fill(pick(msg, current, params), params);
}

/**
 * Label table whose values follow the current language: `STAGE_LABEL[stage]` reads `t(keys[stage])`
 * on every access, so a module-level table does not freeze in the language of the first import.
 */
export function tMap<K extends string>(keys: Record<K, Key>): Record<K, string> {
  const out = {} as Record<K, string>;
  for (const k of Object.keys(keys) as K[]) {
    Object.defineProperty(out, k, { enumerable: true, get: () => t(keys[k]) });
  }
  return out;
}

/** Text in a given language (tests, server-language texts). */
export function tIn(l: Lang, key: Key, params?: Params): string {
  const msg = (l === 'en' ? EN[key] : RU[key]) ?? RU[key];
  return msg === undefined ? key : fill(pick(msg, l, params), params);
}

// ---------- dates and numbers ----------

const cache = new Map<string, Intl.DateTimeFormat | Intl.NumberFormat | Intl.RelativeTimeFormat>();

export function dateFormat(opts: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const k = `d${JSON.stringify(opts)}`;
  let f = cache.get(k) as Intl.DateTimeFormat | undefined;
  if (!f) cache.set(k, (f = new Intl.DateTimeFormat(locale(), opts)));
  return f;
}

export function numberFormat(opts: Intl.NumberFormatOptions = {}): Intl.NumberFormat {
  const k = `n${JSON.stringify(opts)}`;
  let f = cache.get(k) as Intl.NumberFormat | undefined;
  if (!f) cache.set(k, (f = new Intl.NumberFormat(locale(), opts)));
  return f;
}

export function relativeFormat(): Intl.RelativeTimeFormat {
  let f = cache.get('rel') as Intl.RelativeTimeFormat | undefined;
  if (!f) cache.set('rel', (f = new Intl.RelativeTimeFormat(locale(), { numeric: 'auto' })));
  return f;
}

/** Date in the current language: `fmtDate(iso, { day: 'numeric', month: 'short' })`. Empty if no date. */
export function fmtDate(value: string | number | Date | null | undefined, opts: Intl.DateTimeFormatOptions): string {
  if (value === null || value === undefined || value === '') return '';
  const d = value instanceof Date ? value : new Date(value);
  return Number.isNaN(d.getTime()) ? '' : dateFormat(opts).format(d);
}

/** Number in the current language (grouping: «12 345» in ru, «12,345» in en). */
export function fmtNumber(n: number, opts: Intl.NumberFormatOptions = {}): string {
  return numberFormat(opts).format(n);
}
