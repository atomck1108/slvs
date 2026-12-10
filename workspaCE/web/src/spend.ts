// Траты всего приложения (`GET /api/spend`, `board/spend.rs`): типы ответа и расчёты для графиков.
import { fmtNumber, t } from './i18n/index.ts';

/** Деньги и токены части трат. */
export interface Money {
  cost: number;
  exact: number;
  turns: number;
  tokens: number;
  cacheRead: number;
  cacheWrite: number;
  /** Экономия кэша промптов, $ (ходы с ценой модели в таблице). */
  saving: number;
  /** Во что обошлись бы те же ходы без кэша, $. */
  noCache: number;
  savingShare: number | null;
  /** Ходы без цены вовсе — не в `cost`. */
  unpricedTurns: number;
  unpricedTokens: number;
  /** Ходы без цены модели в таблице — не в экономии. */
  unsavedTurns: number;
  unsavedTokens: number;
}

export interface Part extends Money {
  key: string;
  label: string;
}

export interface ProjectSpend extends Money {
  pid: string;
  name: string;
  parts: Part[];
}

export interface ModelSpend extends Money {
  model: string;
}

export interface Bucket {
  start: number;
  label: string;
  cost: number;
  saving: number;
  byProject: Record<string, number>;
  byModel: Record<string, number>;
}

export interface Spend {
  days: number;
  now: number;
  total: Money;
  projects: ProjectSpend[];
  models: ModelSpend[];
  series: Bucket[];
  hourly: boolean;
  /** Первая запись трат вне доски, мс. */
  otherSince: number | null;
  keepDays: number;
  usdRub: number | null;
}

export const PERIODS: { days: number; label: string }[] = [
  { days: 1, get label() { return t('stats.spend.period.day'); } },
  { days: 7, get label() { return t('stats.spend.period.week'); } },
  { days: 30, get label() { return t('stats.spend.period.month'); } },
  { days: 0, get label() { return t('stats.spend.period.all'); } },
];

/** «$12.20», «<$0.01», «−$0.50», «$0». */
export function usd(n: number): string {
  if (!Number.isFinite(n) || Math.abs(n) < 1e-9) return '$0';
  const sign = n < 0 ? '−' : '';
  const a = Math.abs(n);
  if (a < 0.01) return `${sign}<$0.01`;
  return `${sign}$${a >= 1000 ? Math.round(a).toLocaleString('en-US') : a.toFixed(2)}`;
}

/** Подпись оси: «$250», «$2.5», «$0.25», «−$1». */
export function usdTick(n: number): string {
  if (!Number.isFinite(n) || n === 0) return '$0';
  const a = Math.abs(n);
  return `${n < 0 ? '−' : ''}$${a.toLocaleString('en-US', { maximumFractionDigits: a < 1 ? 2 : a < 100 ? 1 : 0 })}`;
}

/** «≈ 1 234 ₽» по курсу; без курса — `null`. */
export function rub(n: number, rate: number | null | undefined): string | null {
  if (!rate || !Number.isFinite(n)) return null;
  return `≈ ${fmtNumber(Math.round(n * rate))} ₽`;
}

/** Доля в процентах: «47 %», меньше процента — с десятой; нет — «—». */
export function percent(share: number | null | undefined): string {
  if (share === null || share === undefined || !Number.isFinite(share)) return '—';
  const p = share * 100;
  return t('stats.percent', { n: Math.abs(p) < 1 && p !== 0 ? fmtNumber(p, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) : Math.round(p) });
}

/** Ряд графика: ключ (проект или модель), подпись. */
export interface Series {
  key: string;
  label: string;
}

/** Сколько рядов в стопке своим цветом; остальные — «Прочее». */
export const MAX_SERIES = 7;
export const OTHER = '__other';

/** Ряды стопки: самые дорогие за период (не больше [`MAX_SERIES`]), остальное — «Прочее». */
export function stackSeries(items: { key: string; label: string; cost: number }[]): Series[] {
  const paid = items.filter((i) => i.cost > 0).sort((a, b) => b.cost - a.cost);
  if (paid.length <= MAX_SERIES) return paid.map(({ key, label }) => ({ key, label }));
  const top = paid.slice(0, MAX_SERIES - 1).map(({ key, label }) => ({ key, label }));
  return [...top, { key: OTHER, label: t('stats.spend.other') }];
}

/** Части стопки отрезка по рядам (что не в рядах — в «Прочее»), снизу вверх. */
export function stackOf(values: Record<string, number>, series: Series[]): { key: string; value: number }[] {
  const keys = new Set(series.map((s) => s.key));
  let other = 0;
  for (const [k, v] of Object.entries(values)) if (!keys.has(k)) other += v;
  return series.map((s) => ({ key: s.key, value: s.key === OTHER ? other : (values[s.key] ?? 0) })).filter((p) => p.value > 0);
}

/** Круглая верхняя граница оси: 1, 2, 2,5 или 5 × 10ⁿ не меньше `v`. */
export function niceMax(v: number): number {
  if (!(v > 0)) return 1;
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v - 1e-12) return m * p;
  return 10 * p;
}

/** Подписи оси X не теснее `minPx`: каждая `step`-я. */
export function labelStep(count: number, width: number, minPx = 44): number {
  if (count <= 0 || width <= 0) return 1;
  return Math.max(1, Math.ceil((count * minPx) / width));
}
