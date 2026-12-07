import { useState } from 'react';
import type { ProjectInfo, WorkTaskDetail } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { dateTime, formatFullTime, formatTime, relativeTime } from '../format.ts';
import { workTaskActions } from '../prompts.ts';
import { TaskChatButton } from './TaskChatButton.tsx';
import { TaskPlanCard } from './AgentPlan.tsx';
import { RedmineActions } from './RedmineDialogs.tsx';
import { Icon } from './Icon.tsx';
import { Markdown } from './Markdown.tsx';
import { ReadinessSteps } from './Readiness.tsx';
import { BranchLine, GitTab } from './TaskDetail.tsx';
import { SOURCE_LABEL, workChatTarget, workTaskRefLabel } from './WorkTaskList.tsx';
import { TaskQualityCard } from './TaskQuality.tsx';
import { TaskScheduleCard } from './TaskSchedule.tsx';
import { TaskEfficiencyCard } from './Efficiency.tsx';
import { TaskVisualCard } from './VisualChecks.tsx';
import { TaskBudgetCard, TaskCostCard, TaskCostChip, scrollToCostCard, useTaskBudget, useTaskCost } from './Budget.tsx';

const PRIORITY_LABEL: Record<string, string> = { urgent: 'срочно', high: 'высокий', low: 'низкий' };

type Tab = 'about' | 'history' | 'note' | 'git';

export function WorkTaskDetailView({
  project,
  taskKey,
  tick,
  onBack,
}: {
  project: ProjectInfo;
  taskKey: string;
  tick: number;
  onBack: () => void;
}) {
  const { data: task, error, loading, reload } = useApi<WorkTaskDetail>(
    `/api/p/${project.id}/task?key=${encodeURIComponent(taskKey)}`,
    tick,
  );
  const { askClaude, notify } = useDesk();
  const [tab, setTab] = useState<Tab>('about');
  const [creating, setCreating] = useState(false);
  // Траты: один запрос на страницу — и чипу в шапке, и карточке «Траты и бюджет».
  const budget = useTaskBudget(project.id, task?.board?.id ?? null, tick);
  const cost = useTaskCost(task && !task.board ? task.key : null, project.id, tick);
  const openCost = () => {
    setTab('about');
    scrollToCostCard();
  };

  if (!task) {
    return (
      <div className="detail">
        {error ? <div className="banner error">{error}</div> : <div className="detail-loading">{loading ? 'Загружаю задачу…' : ''}</div>}
      </div>
    );
  }

  const actions = workTaskActions(project, task);
  const analyze = actions.find((a) => a.key === 'analyze');
  const createNote = async () => {
    setCreating(true);
    try {
      await api(`/api/p/${project.id}/task/note?key=${encodeURIComponent(task.key)}`, { json: {} });
      notify('Заметка создана', 'ok');
      setTab('note');
      void reload();
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setCreating(false);
    }
  };
  // Своя доска: агент — сессия панели («Чат» и «На доске»).
  const mark = task.board ?? null;
  const commitCount = Object.values(task.commits).reduce((n, list) => n + list.length, 0);
  const body = mark?.description || task.issue?.body || task.pr?.body || task.agtx?.description || '';

  return (
    <div className="detail">
      <button
        className="back-btn"
        onClick={onBack}
      >
        <Icon name="back" /> Задачи
      </button>

      <header className="detail-head">
        <div className="detail-kicker">
          <span className={`chip tiny src-${task.source}`}>{mark ? 'доска' : SOURCE_LABEL[task.source]}</span>
          {mark && <span>#{mark.number}</span>}
          {mark && task.pr && (
            <a
              href={task.pr.url}
              target="_blank"
              rel="noreferrer"
              className="kicker-link"
            >
              PR #{task.pr.number} <Icon
                name="external"
                size={13}
              />
            </a>
          )}
          {mark?.agtxId && (
            <span
              className="chip tiny muted"
              title="Номер задачи на старой доске agtx"
            >
              agtx {mark.agtxId.slice(0, 8)}
            </span>
          )}
          {mark ? null : task.url ? (
            <a
              href={task.url}
              target="_blank"
              rel="noreferrer"
              className="kicker-link"
            >
              {workTaskRefLabel(task) || 'ссылка'} <Icon
                name="external"
                size={13}
              />
            </a>
          ) : (
            <span>{workTaskRefLabel(task)}</span>
          )}
          {loading && <span className="spinner small" />}
        </div>
        <h1>{task.title}</h1>
        <div className="detail-meta">
          <span className={`pill stage-${task.stage}`}>{task.statusLabel}</span>
          {mark?.frozen && <span className="chip tiny frozen">{mark.curator ? 'делает куратор' : 'заморожена'}</span>}
          {mark && mark.priority !== 'normal' && <span className="chip tiny">{PRIORITY_LABEL[mark.priority] ?? mark.priority}</span>}
          {mark?.autoFlow && (
            <span
              className="chip tiny accent"
              title="Автопуть: задача сама идёт до Done (git merge)"
            >
              {mark.autoFlow}
            </span>
          )}
          {mark?.dormant && !mark.frozen && <span className="chip tiny muted">стоит: {mark.dormant}</span>}
          {task.bug && <span>{task.bug.where}</span>}
          {task.bug && <span>нашёл: {task.bug.foundBy}</span>}
          {task.issue?.labels.map((l) => (
            <span
              key={l}
              className="chip tiny"
            >
              {l}
            </span>
          ))}
          {task.updated && <span title={dateTime(task.updated)}>обновлена {relativeTime(task.updated)}</span>}
        </div>
        <div className="detail-actions">
          {mark?.redmine && project.features.redmine && (
            <RedmineActions
              project={project.id}
              issue={mark.redmine}
              onDone={() => void reload(true)}
            />
          )}
          {analyze && (
            <button
              className="btn primary"
              onClick={() => askClaude(task.key, analyze.text)}
              title={analyze.hint}
            >
              <Icon name="claude" /> Разобрать с Claude
            </button>
          )}
          <TaskChatButton target={workChatTarget(project.id, task)} />
          {mark && (
            <a
              className="btn ghost"
              href={`#/p/${project.id}/board?task=${mark.number}`}
              title="Карточка на доске"
            >
              На доске
            </a>
          )}
          {task.note ? (
            <a
              className="btn"
              href={task.note.obsidianUrl}
            >
              <Icon name="note" /> Открыть в Obsidian
            </a>
          ) : (
            project.features.notes && (
              <button
                className="btn"
                disabled={creating}
                onClick={() => void createNote()}
              >
                <Icon name="plus" /> Создать заметку
              </button>
            )
          )}
          <button
            className="btn ghost"
            onClick={() => void reload(true)}
            title="Перечитать без кэша"
          >
            <Icon name="refresh" />
          </button>
        </div>
      </header>

      <section className="card readiness-card">
        <div className="readiness-head">
          <div
            className="readiness-pct"
            title={
              mark
                ? `Тот же процент, что на доске${mark.approximate ? ' (примерно, по этапу)' : mark.progressSource === 'git' ? ' (по вехам: план, ветка, коммиты, PR)' : ' (по шагам агента)'}`
                : undefined
            }
          >
            {mark?.approximate && <span className="pct-sign">≈</span>}
            <span className="pct-num">{task.readiness.percent}</span>
            <span className="pct-sign">%</span>
          </div>
          <div className="readiness-next">
            <span className="label">Следующий шаг</span>
            <strong>{task.readiness.next ?? 'Всё сделано'}</strong>
          </div>
          <TaskCostChip
            data={mark ? budget.data : cost}
            noDataHint={!mark}
            onOpen={openCost}
          />
        </div>
        <ReadinessSteps readiness={task.readiness} />
        {task.readiness.warnings.length > 0 && (
          <ul className="warnings">
            {task.readiness.warnings.map((w) => (
              <li key={w}>
                <Icon
                  name="alert"
                  size={14}
                />
                {w.replace(/^⚠️\s*/, '')}
              </li>
            ))}
          </ul>
        )}
      </section>

      {mark ? (
        <TaskPlanCard
          projectId={project.id}
          taskId={mark.id}
          tick={tick}
          mark={mark}
        />
      ) : (
        <TaskPlanCard
          projectId={project.id}
          chatKey={task.key}
          tick={tick}
        />
      )}

      {task.branches.length > 0 && (
        <section className="card">
          <h2 className="card-title">Ветки</h2>
          {task.branches.map((b) => (
            <BranchLine
              key={`${b.repo}:${b.branch}`}
              b={b}
              webUrl={null}
              hasMr={Boolean(task.pr)}
              local={Boolean(mark)}
            />
          ))}
        </section>
      )}

      <div
        className="tabs"
        role="tablist"
      >
        {(
          [
            ['about', 'Описание', null],
            ...(mark ? ([['history', 'История', task.history?.length || null]] as const) : []),
            ['note', 'Заметка', null],
            ['git', 'Коммиты', commitCount || null],
          ] as const
        ).map(([key, label, count]) => (
          <button
            key={key}
            role="tab"
            aria-selected={tab === key}
            className={`tab${tab === key ? ' active' : ''}`}
            onClick={() => setTab(key)}
          >
            {label}
            {count ? <span className="tab-count">{count}</span> : null}
          </button>
        ))}
      </div>

      {tab === 'about' && (
        <div className="tab-body">
          {task.bug && (
            <section className="card">
              <h2 className="card-title">Баг №{task.bug.number}</h2>
              <dl className="kv">
                <dt>Дата</dt>
                <dd>{task.bug.date}</dd>
                <dt>Где</dt>
                <dd>
                  <Markdown text={task.bug.where} />
                </dd>
                <dt>Статус</dt>
                <dd>
                  <Markdown text={task.bug.status} />
                </dd>
                {task.bug.commit && (
                  <>
                    <dt>Коммит</dt>
                    <dd>
                      <code>{task.bug.commit}</code>
                    </dd>
                  </>
                )}
              </dl>
            </section>
          )}
          {task.pr && (
            <p className="muted">
              PR{' '}
              <a
                href={task.pr.url}
                target="_blank"
                rel="noreferrer"
              >
                #{task.pr.number}
              </a>{' '}
              · {task.pr.state.toLowerCase()} · ветка <code>{task.pr.branch}</code>
              {task.pr.mergedAt ? ` · влит ${relativeTime(task.pr.mergedAt)}` : ''}
            </p>
          )}
          {body ? (
            <section className="card">
              <Markdown text={body} />
            </section>
          ) : (
            !task.bug && <div className="empty-small">Описания нет.</div>
          )}
          {mark ? <TaskBudgetCard view={budget} /> : <TaskCostCard data={cost} />}
          {mark && (
            <TaskQualityCard
              projectId={project.id}
              taskId={mark.id}
              tick={tick}
            />
          )}
          {mark && (
            <TaskVisualCard
              projectId={project.id}
              taskId={mark.id}
              tick={tick}
            />
          )}
          {mark && (
            <TaskScheduleCard
              projectId={project.id}
              taskId={mark.id}
              tick={tick}
            />
          )}
          {mark && (
            <TaskEfficiencyCard
              projectId={project.id}
              taskId={mark.id}
              tick={tick}
            />
          )}
        </div>
      )}
      {tab === 'history' && mark && (
        <div className="tab-body">
          {mark.lastReport && (
            <section className="card">
              <h2 className="card-title">Итог агента</h2>
              <Markdown text={mark.lastReport} />
            </section>
          )}
          {task.history?.length ? (
            <ul className="board-history">
              {[...task.history].reverse().map((h, i) => (
                <li key={`${h.at}-${i}`}>
                  <time
                    className="muted nowrap"
                    dateTime={h.at}
                    title={formatFullTime(h.at)}
                  >
                    {formatTime(h.at)}
                  </time>{' '}
                  <span className="chip tiny">{h.kind}</span> {h.text}
                </li>
              ))}
            </ul>
          ) : (
            <div className="empty-small">Истории нет.</div>
          )}
        </div>
      )}
      {tab === 'note' &&
        (task.noteBody ? (
          <section className="card">
            <Markdown text={task.noteBody} />
          </section>
        ) : (
          <div className="empty-small">
            Заметки нет.
            {project.features.notes && (
              <button
                className="btn small"
                disabled={creating}
                onClick={() => void createNote()}
              >
                Создать
              </button>
            )}
          </div>
        ))}
      {tab === 'git' && <GitTab task={task} />}
    </div>
  );
}
