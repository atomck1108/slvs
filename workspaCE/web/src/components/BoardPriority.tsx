// Своя доска: важность задач (чип, ↑/↓, перетаскивание), заморозка и колонки (скрытые, автоскрытие
// пустых Planning/Review, этапы как отметки). Порядок карточек приходит с сервера: живые выше
// стоящих, дальше важность → ручной порядок → возраст.
import { useRef, useState, type PointerEvent } from 'react';
import type { AgtxTask, BoardColumnSettings, TaskPriority } from '../../../shared/types.ts';
import { MERGED_COLUMNS, PHASE_COLUMNS, PRIORITIES, type ColumnLayout } from '../boardColumns.ts';
import { t as tr } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';

export { DEFAULT_COLUMN_SETTINGS, PRIORITIES, columnDropAction, effectiveFrozen, layoutColumns, columnNeighbours, reconcileFrozen, type NeighbourMove } from '../boardColumns.ts';

/** «Скрытые: Planning (0), Review (2)» — нажатие показывает колонку. */
export function HiddenColumnsBar({ hidden, onShow }: { hidden: ColumnLayout['hidden']; onShow: (key: string, manual: boolean) => void }) {
  if (hidden.length === 0) return null;
  return (
    <div className="board-hidden-bar small muted">
      {tr('board.columns.hiddenLabel')}
      {hidden.map((h) => (
        <button
          key={h.col.key}
          className="link-btn"
          title={h.manual ? tr('board.columns.hiddenManual') : tr('board.columns.hiddenEmpty')}
          onClick={() => onShow(h.col.key, h.manual)}
        >
          {h.col.label} ({h.count})
        </button>
      ))}
    </div>
  );
}

/** Меню «Колонки»: автоскрытие пустых, этапы отметками, видимость каждой колонки. */
export function ColumnSettingsMenu({ settings, onChange }: { settings: BoardColumnSettings; onChange: (next: Partial<BoardColumnSettings>) => void }) {
  const cols = settings.mergePhases ? MERGED_COLUMNS : PHASE_COLUMNS;
  const toggle = (key: string, show: boolean) =>
    onChange({ hiddenColumns: show ? settings.hiddenColumns.filter((k) => k !== key) : [...settings.hiddenColumns, key] });
  return (
    <details className="board-columns-menu">
      <summary className="btn ghost">
        <Icon name="panel" /> {tr('board.columns.title')}
      </summary>
      <div className="board-columns-pop">
        <label className="check">
          <input
            type="checkbox"
            checked={settings.autoHideEmpty}
            onChange={(e) => onChange({ autoHideEmpty: e.target.checked })}
          />
          {tr('board.columns.autoHide')}
        </label>
        <label className="check">
          <input
            type="checkbox"
            checked={settings.mergePhases}
            onChange={(e) => onChange({ mergePhases: e.target.checked })}
          />
          {tr('board.columns.merge')}
        </label>
        <div className="small muted">{tr('board.columns.show')}</div>
        {cols.map((c) => (
          <label
            key={c.key}
            className="check"
          >
            <input
              type="checkbox"
              checked={!settings.hiddenColumns.includes(c.key)}
              onChange={(e) => toggle(c.key, e.target.checked)}
            />
            {c.label}
          </label>
        ))}
        <div className="small muted">{tr('board.columns.shared')}</div>
      </div>
    </details>
  );
}

/** Чип важности: выбор уровня (в конец уровня). */
export function PriorityChip({ task, disabled, onSet }: { task: AgtxTask; disabled: boolean; onSet: (level: TaskPriority) => void }) {
  const p = task.priority ?? 'normal';
  return (
    <select
      className={`chip tiny prio prio-${p}`}
      value={p}
      disabled={disabled}
      title={tr('board.columns.priorityTitle')}
      onChange={(e) => onSet(e.target.value as TaskPriority)}
    >
      {PRIORITIES.map((x) => (
        <option
          key={x.value}
          value={x.value}
        >
          {x.label}
        </option>
      ))}
    </select>
  );
}

/** Куда можно бросить: карточка (`data-task-id`) или колонка (`data-col-key`). */
interface DropTarget {
  task: string | null;
  col: string | null;
}

/** Не начинать перетаскивание с кнопок, полей и ссылок карточки. */
const NO_DRAG = 'button, select, input, textarea, a, summary, label, [contenteditable="true"]';

/**
 * Перетаскивание карточек на событиях указателя (не HTML5 drag-and-drop: в WebKitGTK окна
 * S.L.V.S. он ненадёжен — без данных нужного типа WebKit отменяет перетаскивание, а `dragover`
 * не всегда доходит). Бросок на карточку ставит перед ней (и на её уровень); на колонку —
 * `onDropColumn` (переход, если он допустим). Мышь и перо; на сенсорном экране — ↑/↓.
 */
export function useCardDrag(onDrop: (dragged: string, target: AgtxTask) => void, onDropColumn?: (dragged: string, column: string) => void) {
  const [dragging, setDragging] = useState<string | null>(null);
  const [over, setOver] = useState<string | null>(null);
  const [overCol, setOverCol] = useState<string | null>(null);
  const tasks = useRef(new Map<string, AgtxTask>());
  const drop = useRef({ onDrop, onDropColumn });
  drop.current = { onDrop, onDropColumn };

  const begin = (e: PointerEvent<HTMLElement>, t: AgtxTask) => {
    if (e.button !== 0 || e.pointerType === 'touch') return;
    if ((e.target as Element).closest(NO_DRAG)) return;
    const card = e.currentTarget;
    const start = { x: e.clientX, y: e.clientY };
    let ghost: HTMLElement | null = null;
    let target: DropTarget = { task: null, col: null };
    let dx = 0;
    let dy = 0;
    const find = (x: number, y: number): DropTarget => {
      const el = document.elementFromPoint(x, y);
      const taskEl = el?.closest<HTMLElement>('[data-task-id]');
      const colEl = el?.closest<HTMLElement>('[data-col-key]');
      const id = taskEl?.dataset.taskId ?? null;
      return { task: id && id !== t.id ? id : null, col: colEl?.dataset.colKey ?? null };
    };
    const move = (ev: globalThis.PointerEvent) => {
      if (!ghost) {
        if (Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < 6) return;
        const r = card.getBoundingClientRect();
        dx = start.x - r.left;
        dy = start.y - r.top;
        ghost = card.cloneNode(true) as HTMLElement;
        ghost.classList.add('board-card-ghost');
        Object.assign(ghost.style, { position: 'fixed', width: `${r.width}px`, left: '0', top: '0', pointerEvents: 'none', zIndex: '1000' });
        document.body.appendChild(ghost);
        document.body.classList.add('board-dragging');
        setDragging(t.id);
      }
      ev.preventDefault();
      ghost.style.transform = `translate(${ev.clientX - dx}px, ${ev.clientY - dy}px)`;
      target = find(ev.clientX, ev.clientY);
      setOver(target.task);
      setOverCol(target.task ? null : target.col);
    };
    const finish = (commit: boolean) => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', cancel);
      window.removeEventListener('keydown', key);
      if (!ghost) return;
      ghost.remove();
      document.body.classList.remove('board-dragging');
      setDragging(null);
      setOver(null);
      setOverCol(null);
      // Клик после броска не должен нажать карточку под курсором.
      const swallow = (c: MouseEvent) => {
        c.stopPropagation();
        c.preventDefault();
      };
      window.addEventListener('click', swallow, { capture: true, once: true });
      setTimeout(() => window.removeEventListener('click', swallow, { capture: true }), 0);
      if (!commit) return;
      const dropped = target.task ? tasks.current.get(target.task) : undefined;
      if (dropped) drop.current.onDrop(t.id, dropped);
      else if (target.col) drop.current.onDropColumn?.(t.id, target.col);
    };
    const up = () => finish(true);
    const cancel = () => finish(false);
    const key = (k: KeyboardEvent) => {
      if (k.key === 'Escape') finish(false);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', cancel);
    window.addEventListener('keydown', key);
  };

  const props = (t: AgtxTask, enabled: boolean) => {
    tasks.current.set(t.id, t);
    return enabled
      ? { 'data-task-id': t.id, 'data-draggable': 'true', onPointerDown: (e: PointerEvent<HTMLElement>) => begin(e, t) }
      : { 'data-task-id': t.id };
  };
  const colProps = (key: string) => ({ 'data-col-key': key });
  return { props, colProps, over, overCol, dragging };
}
