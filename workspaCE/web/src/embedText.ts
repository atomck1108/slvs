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
  if (!s.enabled) return 'Выключено настройкой bothubUsage.embeddings — уроки и память без отбора по смыслу.';
  if (!s.key) return 'Нет ключа BotHub — уроки и память без отбора по смыслу (подключите BotHub на вкладке CLIProxy).';
  const dims = s.stats.dimensions ?? s.dimensions;
  const model = `${s.model}${dims ? `, ${dims} измерений` : ''}`;
  if (s.paused) return `BotHub недавно не ответил — пауза, пока без отбора (${model}).`;
  return `Работает: ${model}${s.host ? ` через ${s.host}` : ''}.`;
}

/** Строка о последнем запросе; запросов не было — `null`. */
export function embedLastCall(s: EmbedStats): string | null {
  if (!s.calls || s.lastMs == null) return null;
  return `Последний запрос: ${s.lastTexts ?? 0} текст. за ${s.lastMs} мс; всего ${s.calls} запр., ${s.texts} текст.`;
}
