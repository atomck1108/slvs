// Что карточкам доски нужно от `BoardView`: постоянные действия (`CardCtx`) и данные каждой карточки (`CardProps`).
import type { MouseEvent as ReactMouseEvent } from 'react';
import type { AgtxTask, BoardState, ProjectInfo, TaskPriority } from '../../../../shared/types.ts';
import type { TaskChatTarget } from '../../desk.ts';
import type { NeighbourMove, useCardDrag } from '../BoardPriority.tsx';
import type { useModels } from '../ModelPicker.tsx';
import type { useRedmineBoard } from '../RedmineBoardCards.tsx';
import type { useBoardProgress } from '../TaskProgress.tsx';

/** Запуск агента задачи, ждущий выбора модели в диалоге. */
export type Starting = { task: AgtxTask; action: string; label: string };

/** Действия карточек: функции постоянны (зовут свежие обработчики `BoardView`), меняется только с проектом. */
export interface CardHandlers {
  dragProps: ReturnType<typeof useCardDrag>['props'];
  freeze: (t: AgtxTask, frozen: boolean) => Promise<void>;
  setPriority: (id: string, level: TaskPriority, before: string | null) => Promise<void>;
  call: (key: string, fn: () => Promise<unknown>, ok?: string) => Promise<void>;
  move: (t: AgtxTask, action: string, model?: string) => Promise<void>;
  reroute: (t: AgtxTask) => Promise<void>;
  cardClick: (t: AgtxTask) => (e: ReactMouseEvent) => void;
  chatTarget: (t: AgtxTask) => TaskChatTarget;
  cardActions: (t: AgtxTask) => { action: string; label: string; primary?: boolean }[];
  runAction: (t: AgtxTask, a: { action: string; label: string }) => void;
  setStarting: (s: Starting | null) => void;
  setDiffOf: (t: AgtxTask | null) => void;
  setStatsOf: (s: AgtxTask | 'project' | null) => void;
}

export interface CardCtx extends CardHandlers {
  project: ProjectInfo;
}

/**
 * Пропсы карточки (`memo`): постоянный `ctx` и только то, что касается этой карточки, — перетаскивание
 * другой карточки, прогресс соседей или набор в поиске её не перерисовывают.
 */
export interface CardProps {
  ctx: CardCtx;
  t: AgtxTask;
  data: BoardState | null;
  rb: ReturnType<typeof useRedmineBoard>;
  models: ReturnType<typeof useModels>['data'];
  progress: ReturnType<typeof useBoardProgress>[string] | undefined;
  busy: string | null;
  frozen: boolean;
  focused: boolean;
  dragOver: boolean;
  dragging: boolean;
  movable: boolean;
  stageChip: boolean;
  up: NeighbourMove;
  down: NeighbourMove;
}
