// Подробная карточка задачи доски (вид «Подробно»).
import { memo } from 'react';
import { api } from '../../api.ts';
import { t as tr, useLang } from '../../i18n/index.ts';
import { relativeTime } from '../../format.ts';
import { externalSource } from '../../externalAgents.ts';
import { RedmineCardChips } from '../RedmineBoard.tsx';
import { Icon } from '../Icon.tsx';
import { RedmineLinkHint } from '../RedmineBoardCards.tsx';
import { TaskProgress } from '../TaskProgress.tsx';
import { TaskChatButton } from '../TaskChatButton.tsx';
import { QualityLine } from '../TaskQuality.tsx';
import { SchedLine } from '../TaskSchedule.tsx';
import { PRIORITIES, PriorityChip } from '../BoardPriority.tsx';
import type { CardProps } from './cardCtx.ts';
import { LAUNCHES, PHASE_TEXT, STATUS_LABEL, age, nativeActions } from './labels.ts';
import { CardModel } from './ModelTag.tsx';

export const FullCard = memo(function FullCard({
  ctx,
  t,
  data,
  rb,
  models,
  progress,
  busy,
  frozen,
  focused,
  dragOver,
  dragging,
  movable,
  stageChip,
  up,
  down,
  selected,
}: CardProps & { selected: boolean }) {
  useLang();
  const { project, dragProps, freeze, setPriority, call, move, reroute, cardClick, chatTarget, setStarting, setDiffOf } = ctx;
  return (
    <article
      data-task-number={t.number}
      data-fx-key={t.id}
      className={`board-card${selected ? ' selected' : ''}${focused ? ' focused' : ''}${t.phaseStatus === 'blocked' ? ' blocked' : ''}${t.dormant ? ' dormant' : ''}${dragOver ? ' drop-target' : ''}${dragging ? ' dragging' : ''}`}
      {...dragProps(t, movable && busy === null)}
      onClick={cardClick(t)}
    >
      <div className="board-card-top">
        {movable && (
          <PriorityChip
            task={t}
            disabled={busy !== null}
            onSet={(level) => void setPriority(t.id, level, null)}
          />
        )}
        {t.status === 'done' && t.priority && t.priority !== 'normal' && (
          <span className={`chip tiny prio prio-${t.priority}`}>{PRIORITIES.find((p) => p.value === t.priority)?.label}</span>
        )}
        {stageChip && <span className={`chip tiny stage-${t.status}`}>{STATUS_LABEL[t.status]}</span>}
        {frozen && <span className="chip tiny frozen">{t.curator ? tr('board.card.byCurator') : tr('board.card.frozen')}</span>}
        <RedmineCardChips
          board={data}
          task={t}
        />
        <RedmineLinkHint
          rb={rb}
          board={data}
          task={t}
        />
        {t.phaseStatus && (
          <span className={`chip tiny phase-${t.phaseStatus}`}>
            {PHASE_TEXT[t.phaseStatus] ?? t.phaseStatus}
            {t.phaseAgeSecs !== null ? ` · ${age(t.phaseAgeSecs)}` : ''}
          </span>
        )}
        {!t.depsSatisfied && t.status !== 'done' && <span className="chip tiny warn">{tr('board.card.waitingDeps')}</span>}
        {t.readonly && <span className="chip tiny muted" title={tr('board.card.agtxTitle')}>{tr('board.card.fromAgtx')}</span>}
        {t.source === 'curator' && <span className="chip tiny muted">{tr('board.card.fromCurator')}</span>}
        {externalSource(t.source) && (
          <span
            className="chip tiny muted"
            title={tr('board.card.externalTitle')}
          >
            {tr('board.card.from', { name: externalSource(t.source) ?? '' })}
          </span>
        )}
        {t.peers && Object.keys(t.peers).length > 0 && (
          <span
            className="chip tiny muted"
            title={Object.entries(t.peers).map(([id, m]) => `${id}: ${m === 'message' ? tr('board.card.peerMessage') : tr('board.card.peerRead')}`).join('\n')}
          >
            {tr('board.card.peersCount', { n: Object.keys(t.peers).length })}
          </span>
        )}
      </div>
      <strong className="board-card-title">
        {t.number ? <span className="bc-num">#{t.number}</span> : null} {t.title}
      </strong>
      {t.description && <p className="board-card-desc">{t.description}</p>}
      <QualityLine t={t} />
      <SchedLine t={t} />
      <TaskProgress
        status={t.status}
        progress={progress}
      />
      {t.planLine && (
        <p
          className="board-card-plan small muted"
          title={tr('board.card.planTitle', { line: t.planLine })}
        >
          {t.planLine}
        </p>
      )}
      {(t.blockedReason || t.escalation) && t.blockedReason !== t.dormant && <p className="board-card-alert">{t.blockedReason ?? t.escalation}</p>}
      {t.dormant && !frozen && <p className="board-card-dormant small">{tr('board.card.dormant', { reason: t.dormant })}</p>}
      {t.lastReport && (
        <details className="board-card-report">
          <summary className="small muted">{tr('board.card.agentReport')}</summary>
          <p className="small">{t.lastReport}</p>
        </details>
      )}
      {data?.models && t.status !== 'done' && (
        <CardModel
          t={t}
          info={models}
          busy={busy !== null}
          onReroute={() => void reroute(t)}
          boardEffort={data.models.effort}
          onEffort={
            data.engine === 'native'
              ? (effort) =>
                  void call(`${t.id}:effort`, () =>
                    api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/effort`, { json: { effort } }),
                  )
              : undefined
          }
        />
      )}
      <div className="board-card-meta">
        {t.branch && <code className="bname">{t.branch}</code>}
        {t.prUrl && (
          <a
            href={t.prUrl}
            target="_blank"
            rel="noreferrer"
            className="link-small"
          >
            PR #{t.prNumber} <Icon
              name="external"
              size={12}
            />
          </a>
        )}
        {t.updatedAt && <span className="muted small">{relativeTime(t.updatedAt)}</span>}
      </div>
      <div className="board-card-actions">
        {(t.readonly ? [] : nativeActions(t.status, data?.gitPolicy))
          .filter((a) => !frozen || !(LAUNCHES.has(a.action) || a.action === 'move_to_review'))
          .map((a) => (
          <button
            key={a.action}
            className={`btn small${a.primary ? ' primary' : ''}`}
            disabled={busy !== null || !data}
            onClick={() =>
              data?.models && LAUNCHES.has(a.action) && (!t.agent || t.agent === 'claude')
                ? setStarting({ task: t, action: a.action, label: a.label })
                : void move(t, a.action)
            }
          >
            {busy === `${t.id}:${a.action}` && <span className="spinner small" />}
            {a.label}
          </button>
        ))}
        {!t.readonly && <TaskChatButton target={chatTarget(t)} />}
        {!t.readonly && t.status === 'review' && (
          <button
            className="btn small ghost"
            onClick={() => setDiffOf(t)}
          >
            {tr('board.card.diff')}
          </button>
        )}
        {!t.readonly && t.status === 'review' && data?.gitPolicy !== 'ask' && !t.prUrl && (
          <button
            className="btn small ghost"
            disabled={busy !== null}
            title={tr('board.card.pushPrTitle')}
            onClick={() => void call(`${t.id}:pr`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/pr`, { json: {} }), tr('board.card.prOpened'))}
          >
            PR
          </button>
        )}
        {!t.readonly && (t.phaseStatus === 'working' || t.phaseStatus === 'queued' || t.phaseStatus === 'blocked') && (
          <button
            className="btn small ghost"
            disabled={busy !== null}
            title={tr('board.card.cancelTitle')}
            onClick={() => void call(`${t.id}:cancel`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/cancel`, { json: {} }), tr('board.card.agentStopped'))}
          >
            <Icon name="stop" /> {tr('board.card.stop')}
          </button>
        )}
        {movable && (
          <button
            className="btn small ghost"
            disabled={busy !== null}
            title={frozen ? tr('board.card.unfreezeTitle') : tr('board.card.freezeTitle')}
            onClick={() => void freeze(t, !frozen)}
          >
            {frozen ? (t.curator ? tr('board.card.giveBack') : tr('board.card.unfreeze')) : tr('board.card.freeze')}
          </button>
        )}
        {movable && (
          <span className="board-card-order">
            <button
              className="icon-btn"
              disabled={busy !== null || !up}
              title={tr('board.card.higherInQueue')}
              onClick={() => up && void setPriority(t.id, up.level, up.before)}
            >
              ↑
            </button>
            <button
              className="icon-btn"
              disabled={busy !== null || !down}
              title={tr('board.card.lowerInQueue')}
              onClick={() => down && void setPriority(t.id, down.level, down.before)}
            >
              ↓
            </button>
          </span>
        )}
        {t.status === 'backlog' && (
          <button
            className="icon-btn"
            title={tr('board.card.deleteTitle')}
            disabled={busy !== null}
            onClick={() => {
              if (confirm(tr('board.card.deleteConfirm', { title: t.title }))) {
                void call(`${t.id}:delete`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}`, { method: 'DELETE' }), tr('board.card.deleted'));
              }
            }}
          >
            <Icon name="x" />
          </button>
        )}
      </div>
    </article>
  );
});
