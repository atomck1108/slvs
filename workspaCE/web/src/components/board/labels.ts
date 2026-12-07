// Подписи этапов и фаз, переходы карточек и имя модели — общие для доски и её диалогов (`BoardView.tsx`).
import type { AgtxStatus, ModelsInfo } from '../../../../shared/types.ts';
import { shortModel } from '../ModelPicker.tsx';

export const STATUS_LABEL: Record<AgtxStatus, string> = { backlog: 'Backlog', planning: 'Planning', running: 'Running', review: 'Review', done: 'Done' };

export const PHASE_TEXT: Record<string, string> = {
  working: 'работает',
  ready: 'фаза готова',
  blocked: 'ждёт тебя',
  idle: 'тишина',
  exited: 'агент вышел',
  queued: 'в очереди',
  failed: 'ошибка',
  checking: 'проверки',
};

/** Своя доска: переходы зависят от политики git (ask — без слияния панелью). */
export function nativeActions(status: AgtxStatus, git: string | undefined): { action: string; label: string; primary?: boolean }[] {
  if (status !== 'review') return ACTIONS[status];
  return git === 'ask'
    ? [
        { action: 'move_to_done', label: 'В Done (влить вручную)', primary: true },
        { action: 'resume', label: 'Вернуть в работу' },
      ]
    : ACTIONS.review;
}

/** Переходы, которые имеет смысл предложить из колонки; остальное проверит сервер. */
const ACTIONS: Record<AgtxStatus, { action: string; label: string; primary?: boolean }[]> = {
  backlog: [
    { action: 'research', label: 'Research' },
    { action: 'move_to_planning', label: 'В Planning', primary: true },
    { action: 'move_to_running', label: 'Сразу в Running' },
  ],
  planning: [{ action: 'move_to_running', label: 'В Running', primary: true }],
  running: [{ action: 'move_to_review', label: 'В Review', primary: true }],
  review: [
    { action: 'move_to_done_and_merge', label: 'Влить и в Done', primary: true },
    { action: 'resume', label: 'Вернуть в работу' },
  ],
  done: [],
};

/** Переходы, которые запускают агента задачи: перед ними — диалог с моделью. */
export const LAUNCHES = new Set(['research', 'move_to_planning', 'move_to_running', 'resume']);

/** Имя модели для подписи: id → подпись CLIProxy; `auto`, `default`, пусто — словами. */
export function modelName(id: string | null | undefined, info: ModelsInfo | null): string {
  if (!id || id === 'default') return 'Claude Code по умолчанию';
  if (id === 'auto') return 'Авто (Grok)';
  return shortModel(id, info?.models);
}

export function age(secs: number | null): string {
  if (secs === null) return '';
  if (secs < 60) return `${secs} с`;
  if (secs < 3600) return `${Math.round(secs / 60)} мин`;
  return `${Math.round(secs / 3600)} ч`;
}
