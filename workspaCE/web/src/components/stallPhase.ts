// Чем занята модель в текущем ходе — по ленте, а не по таймеру: пишет ответ или работает
// инструментами. Полоса зависания (`SessionDiag.tsx`) не говорит «нет ответа модели», пока идут
// инструменты: длинный Bash без событий — это работа, а не зависание. Чистые функции (тест:
// stallPhase.test.ts).
import type { ChatItem } from '../../../shared/types.ts';

/** Инструмент старше — не считается работой: вероятно, его запись осталась «выполняется» от прерванного хода. */
export const TOOL_ACTIVE = 30 * 60_000;
/** Глубже в ленту хода не смотрим. */
const LOOK_BACK = 200;

/**
 * Что сейчас выполняется: имя инструмента с `running` (не фонового — тот ответа не ждёт и не
 * старше [`TOOL_ACTIVE`]), или `null`. Проход по свежим элементам, через сообщения владельца:
 * вставленное посреди хода сообщение не значит, что инструмент закончил.
 */
export function runningTool(items: ChatItem[], now = Date.now()): string | null {
  for (let i = items.length - 1; i >= 0 && i >= items.length - LOOK_BACK; i--) {
    const it = items[i];
    if (it.kind !== 'tool' || it.status !== 'running' || it.subagent?.background) continue;
    const at = Date.parse(it.ts);
    if (!Number.isFinite(at) || now - at > TOOL_ACTIVE) return null;
    return it.name;
  }
  return null;
}

/** `wait` — ни одного события хода ещё не было, `tools` — последнее событие — вызов инструмента или
 *  его результат, `text` — модель пишет ответ. */
export type Phase = 'wait' | 'tools' | 'text';

export function workPhase(items: ChatItem[], firstEventAt: string | undefined | null): Phase {
  if (!firstEventAt) return 'wait';
  for (let i = items.length - 1; i >= 0 && i >= items.length - LOOK_BACK; i--) {
    const it = items[i];
    if (it.kind === 'assistant') return 'text';
    if (it.kind === 'tool') return 'tools';
  }
  // Событие было, а в ленте его ещё нет (стрим начался) — работа идёт.
  return 'tools';
}
