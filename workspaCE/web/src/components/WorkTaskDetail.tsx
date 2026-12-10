import { useState } from 'react';
import type { ProjectInfo, WorkTaskDetail } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { dateTime, formatFullTime, formatTime, relativeTime } from '../format.ts';
import { t, tMap } from '../i18n/index.ts';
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

const PRIORITY_LABEL: Record<string, string> = tMap({ urgent: 'board.priority.urgent', high: 'board.priority.high', low: 'board.priority.low' });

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
        {error ? <div className="banner error">{error}</div> : <div className="detail-loading">{loading ? t('board.detail.loading') : ''}</div>}
      </div>
    );
  }

  const actions = workTaskActions(project, task);
  const analyze = actions.find((a) => a.key === 'analyze');
  const createNote = async () => {
    setCreating(true);
    try {
      await api(`/api/p/${project.id}/task/note?key=${encodeURIComponent(task.key)}`, { json: {} });
      notify(t('board.work.noteCreated'), 'ok');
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
        <Icon name="back" /> {t('board.detail.back')}
      </button>

      <header className="detail-head">
        <div className="detail-kicker">
          <span className={`chip tiny src-${task.source}`}>{mark ? t('board.source.board') : SOURCE_LABEL[task.source]}</span>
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
              title={t('board.work.agtxNumber')}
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
              {workTaskRefLabel(task) || t('board.work.link')} <Icon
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
          {mark?.frozen && <span className="chip tiny frozen">{mark.curator ? t('board.card.byCurator') : t('board.card.frozen')}</span>}
          {mark && mark.priority !== 'normal' && <span className="chip tiny">{PRIORITY_LABEL[mark.priority] ?? mark.priority}</span>}
          {mark?.autoFlow && (
            <span
              className="chip tiny accent"
              title={t('board.work.autoFlow')}
            >
              {mark.autoFlow}
            </span>
          )}
          {mark?.dormant && !mark.frozen && <span className="chip tiny muted">{t('board.work.onHold', { reason: mark.dormant })}</span>}
          {task.bug && <span>{task.bug.where}</span>}
          {task.bug && <span>{t('board.work.foundBy', { name: task.bug.foundBy })}</span>}
          {task.issue?.labels.map((l) => (
            <span
              key={l}
              className="chip tiny"
            >
              {l}
            </span>
          ))}
          {task.updated && <span title={dateTime(task.updated)}>{t('board.detail.updatedAgo', { when: relativeTime(task.updated) })}</span>}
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
              <Icon name="claude" /> {t('board.detail.analyzeWithClaude')}
            </button>
          )}
          <TaskChatButton target={workChatTarget(project.id, task)} />
          {mark && (
            <a
              className="btn ghost"
              href={`#/p/${project.id}/board?task=${mark.number}`}
              title={t('board.work.boardCard')}
            >
              {t('board.work.onBoard')}
            </a>
          )}
          {task.note ? (
            <a
              className="btn"
              href={task.note.obsidianUrl}
            >
              <Icon name="note" /> {t('board.detail.openObsidian')}
            </a>
          ) : (
            project.features.notes && (
              <button
                className="btn"
                disabled={creating}
                onClick={() => void createNote()}
              >
                <Icon name="plus" /> {t('board.detail.createNote')}
              </button>
            )
          )}
          <button
            className="btn ghost"
            onClick={() => void reload(true)}
            title={t('board.work.reloadNoCache')}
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
                ? `${t('board.work.sameAsBoard')}${mark.approximate ? ` ${t('board.work.byStage')}` : mark.progressSource === 'git' ? ` ${t('board.work.byMilestonesFull')}` : ` ${t('board.work.byAgentSteps')}`}`
                : undefined
            }
          >
            {mark?.approximate && <span className="pct-sign">≈</span>}
            <span className="pct-num">{task.readiness.percent}</span>
            <span className="pct-sign">%</span>
          </div>
          <div className="readiness-next">
            <span className="label">{t('board.detail.nextStep')}</span>
            <strong>{task.readiness.next ?? t('board.detail.allDone')}</strong>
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
          <h2 className="card-title">{t('board.work.branches')}</h2>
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
            ['about', t('board.detail.description'), null],
            ...(mark ? ([['history', t('board.detail.history'), task.history?.length || null]] as const) : []),
            ['note', t('board.detail.tab.note'), null],
            ['git', t('board.detail.tab.commits'), commitCount || null],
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
              <h2 className="card-title">{t('board.work.bugTitle', { n: task.bug.number })}</h2>
              <dl className="kv">
                <dt>{t('board.work.date')}</dt>
                <dd>{task.bug.date}</dd>
                <dt>{t('board.work.where')}</dt>
                <dd>
                  <Markdown text={task.bug.where} />
                </dd>
                <dt>{t('board.work.status')}</dt>
                <dd>
                  <Markdown text={task.bug.status} />
                </dd>
                {task.bug.commit && (
                  <>
                    <dt>{t('board.work.commit')}</dt>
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
              · {task.pr.state.toLowerCase()} · {t('board.work.branch')} <code>{task.pr.branch}</code>
              {task.pr.mergedAt ? ` · ${t('board.work.merged', { when: relativeTime(task.pr.mergedAt) })}` : ''}
            </p>
          )}
          {body ? (
            <section className="card">
              <Markdown text={body} />
            </section>
          ) : (
            !task.bug && <div className="empty-small">{t('board.detail.noDescription')}</div>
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
              <h2 className="card-title">{t('board.card.agentReport')}</h2>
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
            <div className="empty-small">{t('board.work.noHistory')}</div>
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
            {t('board.work.noNote')}
            {project.features.notes && (
              <button
                className="btn small"
                disabled={creating}
                onClick={() => void createNote()}
              >
                {t('board.work.create')}
              </button>
            )}
          </div>
        ))}
      {tab === 'git' && <GitTab task={task} />}
    </div>
  );
}
