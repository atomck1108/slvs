import type { ChatItem, SessionUsage } from '../../shared/types.ts';
import { formatBothubSpend, formatTokens } from './format.ts';
import { t } from './i18n/index.ts';

/** Расход одного хода: запросы BotHub и/или токены Cursor. */
export interface TurnSpend {
  bothub?: { requests: number; caps: number; withCaps: number; cost: number; withCost: number; promptTokens: number; completionTokens: number };
  cursor?: { input: number; output: number; cacheRead: number; cacheCreation: number; total: number };
  labels: { capsLabel: string; costLabel: string };
}

/** Запрос, записанный чуть позже `result` (прослойка пишет запись, когда дочитала ответ). */
const GRACE_MS = 3000;

/**
 * Расход по ходам. Ход Cursor находится по id элемента `result`; запросы BotHub — по времени:
 * всё, что закончилось после прошлого `result` и не позже этого (плюс `GRACE_MS`).
 */
export function turnSpend(items: ChatItem[], usage: SessionUsage | null): Map<string, TurnSpend> {
  const out = new Map<string, TurnSpend>();
  if (!usage) return out;
  const labels = { capsLabel: usage.bothub.capsLabel, costLabel: usage.bothub.costLabel };
  const cursorByResult = new Map(usage.cursor.records.map((r) => [r.resultId, r]));
  const bothub = [...usage.bothub.records].sort((a, b) => Date.parse(a.ts) - Date.parse(b.ts));
  let next = 0;
  let prev = -Infinity;
  for (const item of items) {
    if (item.kind !== 'result') continue;
    const end = Date.parse(item.ts);
    const spend: TurnSpend = { labels };
    const c = cursorByResult.get(item.id);
    if (c) {
      spend.cursor = {
        input: c.inputTokens,
        output: c.outputTokens,
        cacheRead: c.cacheReadTokens,
        cacheCreation: c.cacheCreationTokens,
        total: c.inputTokens + c.outputTokens + c.cacheReadTokens + c.cacheCreationTokens,
      };
    }
    if (Number.isFinite(end)) {
      while (next < bothub.length && Date.parse(bothub[next].ts) <= prev) next++;
      const b = { requests: 0, caps: 0, withCaps: 0, cost: 0, withCost: 0, promptTokens: 0, completionTokens: 0 };
      while (next < bothub.length && Date.parse(bothub[next].ts) <= end + GRACE_MS) {
        const r = bothub[next++];
        b.requests++;
        if (r.caps !== undefined) {
          b.caps += r.caps;
          b.withCaps++;
        }
        if (r.cost !== undefined) {
          b.cost += r.cost;
          b.withCost++;
        }
        b.promptTokens += r.promptTokens ?? 0;
        b.completionTokens += r.completionTokens ?? 0;
      }
      if (b.requests) spend.bothub = b;
      prev = Math.max(prev, end + GRACE_MS);
    }
    if (spend.bothub || spend.cursor) out.set(item.id, spend);
  }
  return out;
}

/** «162 токена», «12,3 тыс. токенов». */
function tokensWord(n: number): string {
  return n < 10_000 ? t('chat.spend.tokens', { n: Math.round(n) }) : t('chat.spend.tokensMany', { n: formatTokens(n) });
}

/** Подпись расхода хода вместо `$0`. */
export function spendText(s: TurnSpend): string {
  const parts: string[] = [];
  if (s.bothub) parts.push(`BotHub: ${formatBothubSpend(s.bothub, s.labels)}`);
  if (s.cursor) parts.push(tokensWord(s.cursor.total));
  return parts.join(' · ');
}

export function spendTitle(s: TurnSpend): string {
  const lines: string[] = [];
  if (s.bothub) {
    lines.push(
      t('chat.spend.bothub', { requests: s.bothub.requests, input: formatTokens(s.bothub.promptTokens), output: formatTokens(s.bothub.completionTokens) }) +
        (s.bothub.withCost ? `; ${s.labels.costLabel}: ${s.bothub.cost}` : ''),
    );
  }
  if (s.cursor) {
    lines.push(
      t('chat.spend.cursor', { input: formatTokens(s.cursor.input), read: formatTokens(s.cursor.cacheRead), write: formatTokens(s.cursor.cacheCreation), output: formatTokens(s.cursor.output) }),
    );
  }
  return lines.join('\n');
}

/** Итог сессии для строки под полем ввода. */
export function sessionSpendText(usage: SessionUsage | null): string {
  if (!usage) return '';
  const parts: string[] = [];
  const b = usage.bothub.records;
  if (b.length) {
    const t = { requests: b.length, caps: 0, withCaps: 0, cost: 0, withCost: 0 };
    for (const r of b) {
      if (r.caps !== undefined) {
        t.caps += r.caps;
        t.withCaps++;
      }
      if (r.cost !== undefined) {
        t.cost += r.cost;
        t.withCost++;
      }
    }
    parts.push(`BotHub ${formatBothubSpend(t, usage.bothub)}`);
  }
  const c = usage.cursor.records;
  if (c.length) {
    const total = c.reduce((n, r) => n + r.inputTokens + r.outputTokens + r.cacheReadTokens + r.cacheCreationTokens, 0);
    parts.push(t('chat.spend.cursorShort', { n: formatTokens(total) }));
  }
  return parts.join(' · ');
}
