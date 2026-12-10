import { useMemo, useState, type KeyboardEvent } from 'react';
import type { AgtxTask, RedmineCheck, Stage, TaskSummary } from '../../../shared/types.ts';
import { api, errorText, useLocalStorage } from '../api.ts';
import { STAGE_LABEL, STAGE_ORDER, isUrgent, trackerTone } from '../format.ts';
import { t as tr, tMap } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';
import { ReadinessBar } from './Readiness.tsx';
import { boardOnlyTasks } from '../taskChat.ts';
import { TaskChatButton } from './TaskChatButton.tsx';

/** Строка списка — не кнопка (внутри своя кнопка «Чат»): Enter и пробел открывают её, как нажатие. */
function rowKeys(open: () => void) {
  return (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return;
    e.preventDefault();
    open();
  };
}

interface Props {
  /** Проект: кнопка «Чат» строки открывает чат задачи в нём. */
  project: string;
  tasks: TaskSummary[] | null;
  loading: boolean;
  error: string | null;
  redmineError: string | null;
  /** После удачной «Проверить» — перечитать задачи. */
  onRetry?: () => void;
  selectedId: number | null;
  onSelect: (id: number) => void;
  /** Задачи своей доски проекта, заведённые не из Redmine (у них нет номера Redmine): иначе их не найти в списке. */
  boardTasks?: AgtxTask[] | null;
  /** Открыть чат агента задачи доски (тот же путь, что у кнопки «Чат» на карточке). */
  onOpenBoardTask?: (task: AgtxTask) => void;
}

const BOARD_STATUS: Record<AgtxTask['status'], string> = { backlog: 'Backlog', planning: 'Planning', running: 'Running', review: 'Review', done: 'Done' };

function matches(task: TaskSummary, query: string): boolean {
  if (!query) return true;
  const q = query.toLowerCase();
  return [
    String(task.id),
    task.title,
    task.redmine?.subject ?? '',
    task.redmine?.status.name ?? '',
    ...(task.redmine?.vectors ?? []),
    ...task.projects.map((p) => p.name),
    ...task.branches.map((b) => b.branch),
  ].some((v) => v.toLowerCase().includes(q));
}

export function TaskList({ project, tasks, loading, error, redmineError, onRetry, selectedId, onSelect, boardTasks, onOpenBoardTask }: Props) {
  const [query, setQuery] = useState('');
  const [collapsed, setCollapsed] = useLocalStorage<Stage[]>('desk.collapsedStages', ['done']);

  const groups = useMemo(() => {
    const filtered = (tasks ?? []).filter((t) => matches(t, query.trim()));
    return STAGE_ORDER.map((stage) => ({ stage, items: filtered.filter((t) => t.stage === stage) })).filter(
      (g) => g.items.length > 0,
    );
  }, [tasks, query]);

  const board = useMemo(() => boardOnlyTasks(boardTasks, query), [boardTasks, query]);
  const [boardCollapsed, setBoardCollapsed] = useLocalStorage<boolean>('desk.collapsedBoardTasks', false);

  const toggle = (stage: Stage) =>
    setCollapsed(collapsed.includes(stage) ? collapsed.filter((s) => s !== stage) : [...collapsed, stage]);

  return (
    <div className="tasklist">
      <div className="tasklist-search">
        <Icon name="search" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={tr('board.list.searchPlaceholder')}
          aria-label={tr('board.list.searchLabel')}
        />
        {query && (
          <button
            className="icon-btn"
            onClick={() => setQuery('')}
            aria-label={tr('board.list.clear')}
          >
            <Icon name="x" />
          </button>
        )}
      </div>

      {redmineError && (
        <RedmineBanner
          error={redmineError}
          onRetry={onRetry}
        />
      )}
      {error && <div className="banner error">{error}</div>}
      {!tasks && loading && <ListSkeleton />}
      {board.length > 0 && (
        <section className="tgroup">
          <button
            className="tgroup-head"
            onClick={() => setBoardCollapsed(!boardCollapsed)}
            aria-expanded={!boardCollapsed}
            title={tr('board.list.boardGroupTitle')}
          >
            <Icon name={boardCollapsed && !query ? 'chevronRight' : 'chevronDown'} />
            <span className="stage-dot dev" />
            <span>{tr('board.list.boardGroup')}</span>
            <span className="tgroup-count">{board.length}</span>
          </button>
          {(!boardCollapsed || query) &&
            board.map((t) => (
              <div
                key={t.id}
                className="trow"
                role="button"
                tabIndex={0}
                onClick={() => onOpenBoardTask?.(t)}
                onKeyDown={rowKeys(() => onOpenBoardTask?.(t))}
                title={tr('board.list.openChat')}
              >
                <div className="trow-top">
                  <span className="trow-id">#{t.number ?? t.id}</span>
                  <span className={`chip tiny stage-${t.status}`}>{BOARD_STATUS[t.status]}</span>
                  {t.phaseStatus === 'working' && <span className="trow-tracker">{tr('board.phase.working')}</span>}
                  <TaskChatButton
                    className="trow-chat"
                    target={{ project, board: t.id, label: `#${t.number ?? ''} · ${t.title}` }}
                  />
                </div>
                <div className="trow-title">{t.title}</div>
              </div>
            ))}
        </section>
      )}
      {tasks && groups.length === 0 && board.length === 0 && <div className="empty-small">{query ? tr('board.list.nothingFound') : tr('board.list.noTasks')}</div>}

      {groups.map(({ stage, items }) => {
        const isCollapsed = collapsed.includes(stage) && !query;
        return (
          <section
            key={stage}
            className="tgroup"
          >
            <button
              className="tgroup-head"
              onClick={() => toggle(stage)}
              aria-expanded={!isCollapsed}
            >
              <Icon name={isCollapsed ? 'chevronRight' : 'chevronDown'} />
              <span className={`stage-dot ${stage}`} />
              <span>{STAGE_LABEL[stage]}</span>
              <span className="tgroup-count">{items.length}</span>
            </button>
            {!isCollapsed &&
              items.map((task) => (
                <TaskRow
                  key={task.id}
                  project={project}
                  task={task}
                  selected={task.id === selectedId}
                  onSelect={onSelect}
                />
              ))}
          </section>
        );
      })}
    </div>
  );
}

function TaskRow({ project, task, selected, onSelect }: { project: string; task: TaskSummary; selected: boolean; onSelect: (id: number) => void }) {
  const tone = trackerTone(task.redmine?.tracker);
  const hasDirty = task.branches.some((b) => b.dirty > 0);
  return (
    <div
      className={`trow${selected ? ' selected' : ''}`}
      role="button"
      tabIndex={0}
      onClick={() => onSelect(task.id)}
      onKeyDown={rowKeys(() => onSelect(task.id))}
      aria-current={selected ? 'true' : undefined}
    >
      <div className="trow-top">
        <span className={`tracker-dot ${tone}`} />
        <span className="trow-id">#{task.id}</span>
        {task.redmine && <span className="trow-tracker">{task.redmine.tracker}</span>}
        {isUrgent(task.redmine?.priority) && <span className="prio">{task.redmine?.priority}</span>}
        <span className="trow-pct">{task.readiness.percent}%</span>
        <TaskChatButton
          className="trow-chat"
          target={{ project, redmine: task.id, label: `#${task.id} · ${task.title}` }}
        />
      </div>
      <div className="trow-title">{task.title}</div>
      <div className="trow-bottom">
        <ReadinessBar readiness={task.readiness} />
        <div className="trow-meta">
          {task.projects.slice(0, 3).map((p) => (
            <span
              key={p.name}
              className={`chip tiny${p.source === 'guess' ? ' guess' : ''}`}
            >
              {p.name}
            </span>
          ))}
          {task.projects.length > 3 && <span className="chip tiny">+{task.projects.length - 3}</span>}
          {hasDirty && (
            <span
              className="meta-icon warn"
              title={tr('board.list.dirty')}
            >
              <Icon
                name="alert"
                size={13}
              />
            </span>
          )}
          {task.note && (
            <span
              className="meta-icon"
              title={tr('board.list.hasNote')}
            >
              <Icon
                name="note"
                size={13}
              />
            </span>
          )}
          {task.sessions > 0 && (
            <span
              className="meta-icon claude"
              title={tr('board.list.sessions', { n: task.sessions })}
            >
              <Icon
                name="claude"
                size={13}
              />
              {task.sessions}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}

function ListSkeleton() {
  return (
    <div className="skeleton-list">
      {Array.from({ length: 6 }, (_, i) => (
        <div
          key={i}
          className="skeleton-row"
        />
      ))}
    </div>
  );
}

const PROBLEM_HINT: Record<NonNullable<RedmineCheck['problem']>, string> = tMap({
  no_key: 'board.list.problem.noKey',
  unauthorized: 'board.list.problem.unauthorized',
  timeout: 'board.list.problem.timeout',
  network: 'board.list.problem.network',
  http: 'board.list.problem.http',
});

/** «Redmine недоступен» с кнопкой «Проверить»: откуда взят ключ (только название) и что ответил Redmine. */
function RedmineBanner({ error, onRetry }: { error: string; onRetry?: () => void }) {
  const [busy, setBusy] = useState(false);
  const [check, setCheck] = useState<RedmineCheck | null>(null);
  const [fail, setFail] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setFail(null);
    try {
      const r = await api<RedmineCheck>('/api/redmine/check', { method: 'POST' });
      setCheck(r);
      if (r.ok) onRetry?.();
    } catch (e) {
      setFail(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={`banner ${check?.ok ? '' : 'warn'}`}>
      <Icon name="alert" />
      <div>
        {!check && <span>{tr('board.list.redmineDown', { error })}</span>}
        {check && (
          <>
            <div>{check.message}</div>
            <div className="muted small">
              {tr('board.list.checkInfo', { url: check.url, source: check.urlSource, key: check.keySource ?? tr('board.list.keyNotFound') })}
            </div>
            {check.problem && <div className="small">{PROBLEM_HINT[check.problem]}</div>}
          </>
        )}
        {fail && <div className="small">{fail}</div>}
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => void run()}
        >
          {busy ? tr('board.list.checking') : tr('board.list.check')}
        </button>
      </div>
    </div>
  );
}
