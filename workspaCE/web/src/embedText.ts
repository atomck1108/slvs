import { t } from './i18n/index.ts';

/** Эмбеддинги через BotHub (`GET /api/embed`, `desk-server/src/embed.rs`): типы и тексты карточки. */

export type EmbedStats = {
  calls: number;
  texts: number;
  lastAt?: string | null;
  lastMs?: number | null;
  lastTexts?: number | null;
  dimensions?: number | null;
  lastError?: string | null;
  lastErrorAt?: string | null;
};

export type EmbedStatus = {
  enabled: boolean;
  key: boolean;
  from?: string | null;
  host?: string | null;
  paused: boolean;
  model: string;
  dimensions?: number | null;
  stats: EmbedStats;
};

/** Главная строка: работает ли отбор по смыслу и почему нет. */
export function embedLine(s: EmbedStatus): string {
  if (!s.enabled) return t('settings.embed.disabled');
  if (!s.key) return t('settings.embed.noKey');
  const dims = s.stats.dimensions ?? s.dimensions;
  const model = `${s.model}${dims ? `, ${t('settings.embed.dims', { n: dims })}` : ''}`;
  if (s.paused) return t('settings.embed.paused', { model });
  return s.host ? t('settings.embed.workingVia', { model, host: s.host }) : t('settings.embed.working', { model });
}

/** Строка о последнем запросе; запросов не было — `null`. */
export function embedLastCall(s: EmbedStats): string | null {
  if (!s.calls || s.lastMs == null) return null;
  return t('settings.embed.lastCall', { last: s.lastTexts ?? 0, ms: s.lastMs, calls: s.calls, texts: s.texts });
}
