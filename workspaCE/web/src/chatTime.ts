import type { ChatItem } from '../../shared/types.ts';
import { dayKey, dayLabel, spanMs } from './format.ts';
import type { ChatUnit, ToolItem } from './toolBrief.ts';

/** Строка ленты: пункт, группа инструментов или разделитель дня. */
export type LogRow<U> = U | { kind: 'day'; id: string; label: string; ts: string };

/** Время пункта или группы (группа — по первому элементу, карточка субагента — по вызову). */
export function rowTs(unit: ChatUnit | ChatItem): string {
  if (unit.kind === 'tools') return unit.items[0]?.ts ?? '';
  if (unit.kind === 'item') return unit.item.ts;
  if (unit.kind === 'subagent') return unit.call?.ts ?? unit.items[0]?.ts ?? '';
  return unit.ts;
}

/**
 * Разделители «Сегодня» / «Вчера» / «11 ноября» перед первым пунктом каждого местного дня.
 * Пункты без времени разделителей не ставят.
 */
export function withDaySeparators<U extends ChatUnit | ChatItem>(units: U[], now: Date = new Date()): LogRow<U>[] {
  const out: LogRow<U>[] = [];
  let day = '';
  for (const u of units) {
    const ts = rowTs(u);
    const key = dayKey(ts);
    if (key && key !== day) {
      day = key;
      out.push({ kind: 'day', id: `day:${key}:${'id' in u ? u.id : u.item.id}`, label: dayLabel(ts, now), ts });
    }
    out.push(u);
  }
  return out;
}

/** Начало группы инструментов и её длительность; длительность — когда все вызовы закончились. */
export function toolsTiming(tools: ToolItem[]): { start: string; durationMs: number | null } {
  const start = tools.reduce((min, t) => (t.ts && (!min || t.ts < min) ? t.ts : min), '');
  if (!start || tools.some((t) => t.status === 'running')) return { start, durationMs: null };
  let end = '';
  for (const t of tools) {
    if (!t.endTs) return { start, durationMs: null };
    if (t.endTs > end) end = t.endTs;
  }
  return { start, durationMs: spanMs(start, end) };
}
