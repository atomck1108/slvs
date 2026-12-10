// Колонки и порядок карточек своей доски — чистые функции (тест: boardColumns.test.ts).
import type { AgtxStatus, AgtxTask, BoardColumnSettings, TaskPriority } from '../../shared/types.ts';
import { t } from './i18n/index.ts';

export const PRIORITIES: { value: TaskPriority; label: string }[] = [
  { value: 'urgent', get label() { return t('board.priority.urgent'); } },
  { value: 'high', get label() { return t('board.priority.high'); } },
  { value: 'normal', get label() { return t('board.priority.normal'); } },
  { value: 'low', get label() { return t('board.priority.low'); } },
];

export const DEFAULT_COLUMN_SETTINGS: BoardColumnSettings = { hiddenColumns: [], autoHideEmpty: true, mergePhases: false, compact: true };

export interface BoardColumn {
  key: string;
  label: string;
  statuses: AgtxStatus[];
}

export const PHASE_COLUMNS: BoardColumn[] = [
  { key: 'backlog', label: 'Backlog', statuses: ['backlog'] },
  { key: 'planning', label: 'Planning', statuses: ['planning'] },
  { key: 'running', label: 'Running', statuses: ['running'] },
  { key: 'review', label: 'Review', statuses: ['review'] },
  { key: 'done', label: 'Done', statuses: ['done'] },
];

export const MERGED_COLUMNS: BoardColumn[] = [
  PHASE_COLUMNS[0],
  { key: 'active', get label() { return t('board.column.active'); }, statuses: ['planning', 'running', 'review'] },
  PHASE_COLUMNS[4],
];

/** Колонки, которые прячутся сами, когда пустые. */
const AUTO_HIDE = new Set(['planning', 'review']);

export interface ColumnLayout {
  visible: { col: BoardColumn; items: AgtxTask[] }[];
  hidden: { col: BoardColumn; count: number; manual: boolean }[];
}

/** Сколько в колонке карточек не своей доски (задачи Redmine: `redmineBoard.ts`). */
export function extraCount(col: BoardColumn, extra: Partial<Record<AgtxStatus, number>>): number {
  return col.statuses.reduce((n, s) => n + (extra[s] ?? 0), 0);
}

/** Раскладка по колонкам: видимые с карточками и скрытые (вручную или пустые).
 * `extra` — карточки не своей доски по этапам: колонка с ними не пустая, и счёт скрытой их учитывает. */
export function layoutColumns(
  tasks: AgtxTask[],
  settings: BoardColumnSettings,
  revealed: Set<string>,
  extra: Partial<Record<AgtxStatus, number>> = {},
): ColumnLayout {
  const cols = settings.mergePhases ? MERGED_COLUMNS : PHASE_COLUMNS;
  const out: ColumnLayout = { visible: [], hidden: [] };
  for (const col of cols) {
    const items = tasks.filter((t) => col.statuses.includes(t.status));
    const count = items.length + extraCount(col, extra);
    const manual = settings.hiddenColumns.includes(col.key);
    const auto = settings.autoHideEmpty && AUTO_HIDE.has(col.key) && count === 0;
    if ((manual || auto) && !revealed.has(col.key)) out.hidden.push({ col, count, manual });
    else out.visible.push({ col, items });
  }
  return out;
}

/** Куда встать задаче при ↑ или ↓: уровень и id карточки, перед которой встать (`null` — в конец уровня). */
export type NeighbourMove = { level: TaskPriority; before: string | null } | null;

/**
 * ↑ и ↓ для всех карточек колонки одним проходом (среди карточек той же группы: живые или стоящие).
 * Карточки без соседа в эту сторону — `null`.
 */
export function columnNeighbours(items: AgtxTask[]): Map<string, { up: NeighbourMove; down: NeighbourMove }> {
  const out = new Map<string, { up: NeighbourMove; down: NeighbourMove }>();
  for (const dormant of [false, true]) {
    const group = items.filter((x) => Boolean(x.dormant) === dormant);
    group.forEach((t, i) => {
      const prev = group[i - 1];
      const next = group[i + 1];
      const after = group[i + 2];
      const level = next ? (next.priority ?? 'normal') : null;
      out.set(t.id, {
        up: prev ? { level: prev.priority ?? 'normal', before: prev.id } : null,
        down: next && level ? { level, before: after && (after.priority ?? 'normal') === level ? after.id : null } : null,
      });
    });
  }
  return out;
}


/**
 * Переход при броске карточки на колонку своей доски: действие (как у кнопок) или `null` —
 * туда нельзя (назад, через Done, из agtx); тогда бросок только меняет порядок.
 */
export function columnDropAction(status: AgtxStatus, column: string, git: string | undefined): string | null {
  if (status === 'done') return null;
  switch (column) {
    case 'planning':
      return status === 'backlog' ? 'move_to_planning' : null;
    case 'running':
      return status === 'backlog' || status === 'planning' ? 'move_to_running' : null;
    case 'active':
      return status === 'backlog' ? 'move_to_planning' : null;
    case 'review':
      return status === 'planning' || status === 'running' ? 'move_to_review' : null;
    case 'done':
      return status === 'review' ? (git === 'ask' ? 'move_to_done' : 'move_to_done_and_merge') : null;
    default:
      return null;
  }
}

/** Заморозка с учётом нажатий, ответ на которые ещё не пришёл (кнопка меняется сразу). */
export function effectiveFrozen(t: AgtxTask, pending: Record<string, boolean>): boolean {
  return pending[t.id] ?? Boolean(t.frozen);
}

/** Снять ожидание там, где сервер уже прислал то же состояние (или задачи больше нет). */
export function reconcileFrozen(pending: Record<string, boolean>, tasks: AgtxTask[]): Record<string, boolean> {
  const next: Record<string, boolean> = {};
  for (const [id, frozen] of Object.entries(pending)) {
    const t = tasks.find((x) => x.id === id);
    if (t && Boolean(t.frozen) !== frozen) next[id] = frozen;
  }
  return Object.keys(next).length === Object.keys(pending).length ? pending : next;
}
