import type { ChatItem } from '../../shared/types.ts';
import { clip, toolBrief, type ToolItem } from './toolBrief.ts';
import { spanMs } from './format.ts';
import { t } from './i18n/index.ts';

/** Вызов субагента: Task (старое имя) или Agent. Его сообщения и инструменты — с `parentId` = id вызова. */
export function isSubagentCall(item: ChatItem): item is ToolItem {
  return item.kind === 'tool' && (item.name === 'Agent' || item.name === 'Task');
}

/** Чей элемент: id вызова субагента или null (лента верхнего уровня). */
export function parentOf(item: ChatItem): string | null {
  return item.kind === 'tool' || item.kind === 'assistant' ? item.parentId : null;
}

/**
 * Окно ленты с хвоста: элементы от `from` и всё дерево их субагентов. Вызов субагента, начатый раньше окна,
 * попадает в окно целиком (со своей лентой), а не обрывком без карточки.
 */
export function windowWithSubagents(items: ChatItem[], from: number): ChatItem[] {
  if (from <= 0) return items;
  const parent = new Map<string, string | null>();
  for (const i of items) parent.set(i.id, parentOf(i));
  const root = (id: string): string => {
    let cur = id;
    for (let k = 0; k < 64; k++) {
      const p = parent.get(cur);
      if (p === undefined || p === null) return cur;
      cur = p;
    }
    return cur;
  };
  const roots = new Set<string>();
  for (let k = from; k < items.length; k++) roots.add(root(items[k].id));
  // Есть ли в окне хоть что-то из субагентов, начатых раньше; нет — обычный хвост.
  let outside = false;
  for (let k = 0; k < from && !outside; k++) outside = roots.has(root(items[k].id));
  return outside ? items.filter((i, k) => k >= from || roots.has(root(i.id))) : items.slice(from);
}

export type SubagentState = 'running' | 'background' | 'ok' | 'error';

/** Состояние карточки: по вызову; без вызова (начало ленты не загружено) — по её инструментам. */
export function subagentState(call: ToolItem | null, items: ChatItem[]): SubagentState {
  if (!call) return items.some((i) => i.kind === 'tool' && i.status === 'running') ? 'running' : 'ok';
  if (call.status === 'running') return call.subagent?.background ? 'background' : 'running';
  return call.status === 'ok' ? 'ok' : 'error';
}

/** Длительность работы: законченный — от запуска до результата; идёт — до `now`. null — неизвестна. */
export function subagentDurationMs(call: ToolItem | null, now: number): number | null {
  if (!call?.ts) return null;
  if (call.status === 'running') return Math.max(0, now - Date.parse(call.ts));
  return call.endTs ? spanMs(call.ts, call.endTs) : null;
}

/** Строка под заголовком: начало итога; пока идёт — последнее действие субагента. */
export function subagentSummary(call: ToolItem | null, items: ChatItem[], max = 220): string {
  if (call && call.status !== 'running' && call.result) return clip(call.result.replace(/\s+/g, ' ').trim(), max);
  for (let k = items.length - 1; k >= 0; k--) {
    const i = items[k];
    if (i.kind === 'tool') return toolBrief(i.name, i.input, i.result).text;
    if (i.kind === 'assistant' && i.text.trim()) return clip(i.text.replace(/\s+/g, ' ').trim(), max);
  }
  return '';
}

/** Описание задачи и тип субагента из входа вызова. */
export function subagentTitle(call: ToolItem | null): { description: string; type: string; prompt: string } {
  const input = (call?.input ?? {}) as Record<string, unknown>;
  const str = (v: unknown) => (typeof v === 'string' ? v.trim() : '');
  return { description: str(input.description) || t('chat.subagent.default'), type: str(input.subagent_type) || (call ? 'general-purpose' : ''), prompt: str(input.prompt) };
}
