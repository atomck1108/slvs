/**
 * Тексты «Места на диске» (`desk-server/src/disk.rs`): размеры, итог чистки, плашка «мало места».
 * Отдельно от компонента — чтобы проверять тестами.
 */

import { fmtNumber, t, tMap } from './i18n/index.ts';

export interface DiskSettingsData {
  buildCacheMaxGb: number;
  logKeepDays: number;
  logMaxMb: number;
  minFreeGb: number;
}

export interface DiskCleanReport {
  at: string;
  /** `manual` — «Очистить сейчас», `low` — мало места, `cap` — плановая (потолки). */
  reason: 'manual' | 'low' | 'cap' | string;
  cache: { before: number; after: number; removed: string[]; over: boolean };
  logs: { before: number; after: number; removed: string[]; truncated: string[] };
  freed: number;
}

export interface DiskExternal {
  name: string;
  path: string;
  bytes: number;
  command: string;
}

export interface DiskUsage {
  settings: DiskSettingsData;
  defaults: DiskSettingsData;
  dataDir: string;
  free: number | null;
  low: boolean;
  cache: { total: number; base: number; active: number; other: number; copies: number };
  logs: number;
  logFiles: number;
  external: DiskExternal[];
  lastClean: DiskCleanReport | null;
}

export interface DiskStatus {
  low: boolean;
  free: number | null;
  minFree: number;
  lastClean: DiskCleanReport | null;
}

const GB = 1024 ** 3;
const MB = 1024 ** 2;

/** Размер для людей: «3,3 ГБ», «97 МБ», «12 КБ». */
export function diskSize(bytes: number | null | undefined): string {
  if (bytes == null || !Number.isFinite(bytes)) return '?';
  if (bytes >= GB) return t('setup.disk.gb', { n: fmtNumber(bytes / GB, { minimumFractionDigits: 1, maximumFractionDigits: 1 }) });
  if (bytes >= MB) return t('common.size.mb', { n: Math.round(bytes / MB) });
  if (bytes >= 1024) return t('common.size.kb', { n: Math.round(bytes / 1024) });
  return t('common.size.b', { n: bytes });
}

const REASON = tMap({ manual: 'setup.disk.reason.manual', low: 'setup.disk.reason.low', cap: 'setup.disk.reason.cap' }) as Record<string, string>;

/** Итог чистки одной строкой. */
export function cleanSummary(r: DiskCleanReport): string {
  const what = REASON[r.reason] ?? r.reason;
  const parts: string[] = [];
  if (r.cache.removed.length) parts.push(t('setup.disk.cacheCopies', { n: r.cache.removed.length }));
  const logs = r.logs.removed.length + r.logs.truncated.length;
  if (logs) parts.push(t('setup.disk.logs', { n: logs }));
  const freed = r.freed > 0 ? t('setup.disk.freed', { size: diskSize(r.freed) }) : t('setup.disk.nothing');
  return t('setup.disk.summary', { what, freed, parts: parts.length ? ` (${parts.join(', ')})` : '' });
}

/** Текст плашки «мало места» в шапке, `null` — плашки нет. */
export function lowBannerText(s: DiskStatus | null): string | null {
  if (!s?.low) return null;
  let text = t('setup.disk.low', { free: diskSize(s.free), min: diskSize(s.minFree) });
  if (s.lastClean && (s.lastClean.reason === 'low' || s.lastClean.reason === 'manual')) {
    const result = s.lastClean.freed > 0 ? t('setup.disk.freed', { size: diskSize(s.lastClean.freed) }) : t('setup.disk.nothingMore');
    text += t('setup.disk.autoClean', { result });
  }
  return text;
}

/** Поля потолков из формы → JSON для `POST /api/disk/settings` (пустые и битые не отправляются). */
export function settingsPatch(draft: Record<keyof DiskSettingsData, string>): Partial<DiskSettingsData> {
  const out: Partial<DiskSettingsData> = {};
  for (const k of Object.keys(draft) as (keyof DiskSettingsData)[]) {
    const v = Number(draft[k].replace(',', '.').trim());
    if (draft[k].trim() && Number.isFinite(v) && v >= 0) out[k] = k === 'logKeepDays' || k === 'logMaxMb' ? Math.round(v) : v;
  }
  return out;
}
