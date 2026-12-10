import { useMemo, useState, type KeyboardEvent } from 'react';
import type { Stage, WorkSource, WorkTask } from '../../../shared/types.ts';
import { useLocalStorage } from '../api.ts';
import { STAGE_LABEL, STAGE_ORDER, relativeTime } from '../format.ts';
import { t as tr, tMap } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';
import { ReadinessBar } from './Readiness.tsx';
import { TaskChatButton } from './TaskChatButton.tsx';
import type { TaskChatTarget } from '../desk.ts';

/** Чат задачи из строки: задача своей доски — её агент, остальные (баг, заметка, PR) — по ключу страницы. */
export function workChatTarget(projectId: string, task: WorkTask): TaskChatTarget {
  const label = `${workTaskRefLabel(task)} ${task.title}`.trim();
  return task.board ? { project: projectId, board: task.board.id, label } : { project: projectId, key: task.key, label };
}

export const SOURCE_LABEL: Record<WorkSource, string> = tMap({
  agtx: 'board.source.agtx',
  board: 'board.source.board',
  pr: 'board.source.pr',
  issue: 'board.source.issue',
  bug: 'board.source.bug',
  note: 'board.source.note',
});

/** Короткий номер задачи: #12, №3, первые символы id задачи agtx. */
export function workTaskRefLabel(task: WorkTask): string {
  // Задача своей доски — её номер в проекте (как на доске); PR и agtx — вторичные отметки.
  if (task.board?.number) return `#${task.board.number}`;
  if (task.pr) return `#${task.pr.number}`;
  if (task.issue) return `#${task.issue.number}`;
  if (task.bug) return `№${task.bug.number}`;
  if (task.agtx) return task.agtx.id.slice(0, 6);
  return '';
}

function matches(task: WorkTask, query: string): boolean {
  if (!query) return true;
  const q = query.toLowerCase();
  return [
    task.key,
    task.title,
    task.statusLabel,
    task.bug?.where ?? '',
    ...task.branches.map((b) => b.branch),
    ...(task.issue?.labels ?? []),
  ].some((v) => v.toLowerCase().includes(q));
}

interface Props {
  projectId: string;
  tasks: WorkTask[] | null;
  loading: boolean;
  error: string | null;
  errors: string[];
  selectedKey: string | null;
  onSelect: (key: string) => void;
}

export function WorkTaskList({ projectId, tasks, loading, error, errors, selectedKey, onSelect }: Props) {
  const [query, setQuery] = useState('');
  const [sources, setSources] = useLocalStorage<WorkSource[]>(`desk.${projectId}.hiddenSources`, []);
  const [collapsed, setCollapsed] = useLocalStorage<Stage[]>(`desk.${projectId}.collapsedStages`, ['done']);

  const present = useMemo(() => [...new Set((tasks ?? []).map((t) => t.source))], [tasks]);
  const groups = useMemo(() => {
    const filtered = (tasks ?? []).filter((t) => !sources.includes(t.source) && matches(t, query.trim()));
    return STAGE_ORDER.map((stage) => ({ stage, items: filtered.filter((t) => t.stage === stage) })).filter((g) => g.items.length);
  }, [tasks, query, sources]);

  const toggle = (stage: Stage) =>
    setCollapsed(collapsed.includes(stage) ? collapsed.filter((s) => s !== stage) : [...collapsed, stage]);
  const toggleSource = (s: WorkSource) => setSources(sources.includes(s) ? sources.filter((x) => x !== s) : [...sources, s]);

  return (
    <div className="tasklist">
      <div className="tasklist-search">
        <Icon name="search" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={tr('board.work.searchPlaceholder')}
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
      {present.length > 1 && (
        <div className="source-filter">
          {present.map((s) => (
            <button
              key={s}
              className={`chip tiny src-${s}${sources.includes(s) ? ' off' : ''}`}
              onClick={() => toggleSource(s)}
              aria-pressed={!sources.includes(s)}
              title={sources.includes(s) ? tr('common.show') : tr('common.hide')}
            >
              {SOURCE_LABEL[s]}
            </button>
          ))}
        </div>
      )}

      {errors.map((e) => (
        <div
          key={e}
          className="banner warn"
        >
          <Icon name="alert" />
          <span>{e}</span>
        </div>
      ))}
      {error && <div className="banner error">{error}</div>}
      {!tasks && loading && <div className="empty-small">{tr('board.work.collecting')}</div>}
      {tasks && groups.length === 0 && <div className="empty-small">{query ? tr('board.list.nothingFound') : tr('board.list.noTasks')}</div>}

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
                <div
                  key={task.key}
                  className={`trow${task.key === selectedKey ? ' selected' : ''}`}
                  role="button"
                  tabIndex={0}
                  onClick={() => onSelect(task.key)}
                  onKeyDown={(e: KeyboardEvent<HTMLDivElement>) => {
                    if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return;
                    e.preventDefault();
                    onSelect(task.key);
                  }}
                  aria-current={task.key === selectedKey ? 'true' : undefined}
                >
                  <div className="trow-top">
                    <span className={`chip tiny src-${task.source}`}>{task.board ? tr('board.source.board') : SOURCE_LABEL[task.source]}</span>
                    {task.board && task.pr && <span className="chip tiny">PR #{task.pr.number}</span>}
                    {task.board?.agtxId && <span className="chip tiny muted">agtx {task.board.agtxId}</span>}
                    {task.board?.frozen && <span className="chip tiny frozen">{task.board.curator ? tr('board.card.byCurator') : tr('board.card.frozen')}</span>}
                    <span className="trow-id">{workTaskRefLabel(task)}</span>
                    <span className="trow-tracker ellipsis">{task.statusLabel}</span>
                    {(task.board?.phase ?? task.agtx?.phaseStatus) === 'blocked' && <span className="prio attn">{tr('board.phase.blocked')}</span>}
                    <span
                      className="trow-pct"
                      title={task.board ? `${tr('board.work.boardProgress')}${task.board.approximate ? ` ${tr('board.work.byStage')}` : task.board.progressSource === 'git' ? ` ${tr('board.work.byMilestones')}` : ` ${tr('board.work.bySteps')}`}` : undefined}
                    >
                      {task.board?.approximate ? '≈' : ''}
                      {task.readiness.percent}%
                    </span>
                    <TaskChatButton
                      className="trow-chat"
                      target={workChatTarget(projectId, task)}
                    />
                  </div>
                  <div className="trow-title">{task.title}</div>
                  <div className="trow-bottom">
                    <ReadinessBar readiness={task.readiness} />
                    <div className="trow-meta">
                      {task.bug && <span className="chip tiny ellipsis">{task.bug.where.split(/[`\s]/).filter(Boolean)[0]}</span>}
                      {task.branches.some((b) => b.dirty > 0) && (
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
                      {task.updated && <span className="muted small nowrap">{relativeTime(task.updated)}</span>}
                    </div>
                  </div>
                </div>
              ))}
          </section>
        );
      })}
    </div>
  );
}
