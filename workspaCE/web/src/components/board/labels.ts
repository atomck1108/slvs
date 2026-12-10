// Подписи этапов и фаз, переходы карточек и имя модели — общие для доски и её диалогов (`BoardView.tsx`).
import type { AgtxStatus, ModelsInfo } from '../../../../shared/types.ts';
import { t as tr, tMap } from '../../i18n/index.ts';
import { shortModel } from '../ModelPicker.tsx';

export const STATUS_LABEL: Record<AgtxStatus, string> = { backlog: 'Backlog', planning: 'Planning', running: 'Running', review: 'Review', done: 'Done' };

export const PHASE_TEXT: Record<string, string> = tMap({
  working: 'board.phase.working',
  ready: 'board.phase.ready',
  blocked: 'board.phase.blocked',
  idle: 'board.phase.idle',
  exited: 'board.phase.exited',
  queued: 'board.phase.queued',
  failed: 'board.phase.failed',
  checking: 'board.phase.checking',
});

/** Своя доска: переходы зависят от политики git (ask — без слияния панелью). */
export function nativeActions(status: AgtxStatus, git: string | undefined): { action: string; label: string; primary?: boolean }[] {
  if (status !== 'review') return actions()[status];
  return git === 'ask'
    ? [
        { action: 'move_to_done', label: tr('board.action.toDoneManual'), primary: true },
        { action: 'resume', label: tr('board.action.resume') },
      ]
    : actions().review;
}

/** Переходы, которые имеет смысл предложить из колонки; остальное проверит сервер. */
const actions = (): Record<AgtxStatus, { action: string; label: string; primary?: boolean }[]> => ({
  backlog: [
    { action: 'research', label: 'Research' },
    { action: 'move_to_planning', label: tr('board.action.toPlanning'), primary: true },
    { action: 'move_to_running', label: tr('board.action.straightToRunning') },
  ],
  planning: [{ action: 'move_to_running', label: tr('board.action.toRunning'), primary: true }],
  running: [{ action: 'move_to_review', label: tr('board.action.toReview'), primary: true }],
  review: [
    { action: 'move_to_done_and_merge', label: tr('board.action.mergeToDone'), primary: true },
    { action: 'resume', label: tr('board.action.resume') },
  ],
  done: [],
});

/** Переходы, которые запускают агента задачи: перед ними — диалог с моделью. */
export const LAUNCHES = new Set(['research', 'move_to_planning', 'move_to_running', 'resume']);

/** Имя модели для подписи: id → подпись CLIProxy; `auto`, `default`, пусто — словами. */
export function modelName(id: string | null | undefined, info: ModelsInfo | null): string {
  if (!id || id === 'default') return tr('board.model.default');
  if (id === 'auto') return tr('board.model.auto');
  return shortModel(id, info?.models);
}

export function age(secs: number | null): string {
  if (secs === null) return '';
  if (secs < 60) return tr('common.dur.s', { s: secs });
  if (secs < 3600) return tr('board.age.min', { n: Math.round(secs / 60) });
  return tr('board.age.hour', { n: Math.round(secs / 3600) });
}
