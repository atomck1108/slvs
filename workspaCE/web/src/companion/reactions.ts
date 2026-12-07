// Реакции компаньона на события доски (`/api/events`, та же шина, что у уведомлений доски).
// Чистые функции (тест: companion.test.ts).

import type { DeskEvent } from '../../../shared/types.ts';
import type { Cue } from './tags.ts';

export interface Reaction extends Cue {
  /** Подпись-облачко рядом с аватаром. */
  say?: string;
  /** Тег из ответа куратора (закрытое по симпатии движение — отказ, а не тишина). */
  fromTag?: boolean;
  /** Реплика `[say]` ответа куратора: id ответа и номер тега — голос озвучивает её один раз. */
  sayId?: string;
  /** Пришёл ответ (даже без тегов): аватар поворачивается лицом к хозяину. */
  attend?: boolean;
}

/** Что делать на событие: новые «работающие» задачи и разовая реакция. */
export function boardReaction(event: DeskEvent, project: string, working: ReadonlySet<string>): { working: Set<string>; reaction: Reaction | null } {
  const next = new Set(working);
  if (event.type === 'board-pulse') {
    if (event.project !== project) return { working: next, reaction: null };
    const label = event.number ? `#${event.number}` : event.title;
    switch (event.kind) {
      case 'working':
        next.add(event.task);
        return { working: next, reaction: working.size === 0 ? { emotion: 'relaxed', say: `Взялась за ${label}` } : null };
      case 'idle':
        next.delete(event.task);
        return { working: next, reaction: null };
      case 'done':
        next.delete(event.task);
        return { working: next, reaction: { emotion: 'happy', motion: 'tummy', say: `${label} влита — ням, наелась!` } };
      case 'failed':
        next.delete(event.task);
        return { working: next, reaction: { emotion: 'sad', motion: 'facepalm', say: `${label}: не вышло…` } };
    }
  }
  if (event.type === 'approval-new' && event.approval.projectId === project && event.approval.state === 'pending') {
    const a = event.approval;
    const who = a.taskKey ? `Задача ${a.taskKey}` : 'Агент';
    const asks = a.kind === 'question' || a.kind === 'digest';
    return { working: next, reaction: asks ? { emotion: 'surprised', motion: 'think', say: `${who} спрашивает` } : { emotion: 'surprised', motion: 'wave', say: `${who} ждёт разрешения` } };
  }
  return { working: next, reaction: null };
}

/** Начальный набор «работающих» задач из `/api/p/:id/chats`. */
export function workingFromChats(tasks: { id: string; working: boolean }[] | undefined): Set<string> {
  return new Set((tasks ?? []).filter((t) => t.working).map((t) => t.id));
}
