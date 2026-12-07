/**
 * Тексты «Места на диске» (`desk-server/src/disk.rs`): размеры, итог чистки, плашка «мало места».
 * Отдельно от компонента — чтобы проверять тестами.
 */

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
  if (bytes >= GB) return `${(bytes / GB).toFixed(1).replace('.', ',')} ГБ`;
  if (bytes >= MB) return `${Math.round(bytes / MB)} МБ`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} КБ`;
  return `${bytes} Б`;
}

const REASON: Record<string, string> = { manual: '«Очистить сейчас»', low: 'авточистка (мало места)', cap: 'по потолкам' };

/** Итог чистки одной строкой. */
export function cleanSummary(r: DiskCleanReport): string {
  const what = REASON[r.reason] ?? r.reason;
  const parts: string[] = [];
  if (r.cache.removed.length) parts.push(`копий кэша: ${r.cache.removed.length}`);
  const logs = r.logs.removed.length + r.logs.truncated.length;
  if (logs) parts.push(`журналов: ${logs}`);
  const freed = r.freed > 0 ? `освобождено ${diskSize(r.freed)}` : 'нечего удалять';
  return `${what}: ${freed}${parts.length ? ` (${parts.join(', ')})` : ''}`;
}

/** Текст плашки «мало места» в шапке, `null` — плашки нет. */
export function lowBannerText(s: DiskStatus | null): string | null {
  if (!s?.low) return null;
  let t = `Мало места на диске: свободно ${diskSize(s.free)} (порог ${diskSize(s.minFree)}).`;
  if (s.lastClean && (s.lastClean.reason === 'low' || s.lastClean.reason === 'manual')) {
    t += ` Авточистка: ${s.lastClean.freed > 0 ? `освобождено ${diskSize(s.lastClean.freed)}` : 'удалять больше нечего'}.`;
  }
  return t;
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
