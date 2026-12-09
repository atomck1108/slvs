// Компактная карточка задачи доски (вид по умолчанию).
import { memo } from 'react';
import { api } from '../../api.ts';
import { relativeTime } from '../../format.ts';
import { externalSource } from '../../externalAgents.ts';
import { RedmineCardChips } from '../RedmineBoard.tsx';
import { RedmineLinkHint } from '../RedmineBoardCards.tsx';
import { guessProvider } from '../ModelPicker.tsx';
import { TaskProgress } from '../TaskProgress.tsx';
import { TaskChatButton } from '../TaskChatButton.tsx';
import { QualityLine } from '../TaskQuality.tsx';
import { SchedLine } from '../TaskSchedule.tsx';
import { BudgetChip } from '../Budget.tsx';
import { PRIORITIES, PriorityChip } from '../BoardPriority.tsx';
import type { CardProps } from './cardCtx.ts';
import { PHASE_TEXT, STATUS_LABEL, age, modelName } from './labels.ts';
import { CardModel } from './ModelTag.tsx';

  /** Компактная карточка: строка заголовка, 2 строки описания, строка сведений, тонкий прогресс,
   * главное действие, «Чат» и «⋯» с остальным; решение Grok и итог агента — по нажатию. */
export const CompactCard = memo(function CompactCard({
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
}: CardProps) {
  const { project, dragProps, freeze, setPriority, call, reroute, cardClick, chatTarget, cardActions, runAction, setDiffOf, setStatsOf } = ctx;
  const actions = cardActions(t);
  const primary = actions.find((a) => a.primary) ?? actions[0];
  const rest = actions.filter((a) => a !== primary);
  const stop = !t.readonly && (t.phaseStatus === 'working' || t.phaseStatus === 'queued' || t.phaseStatus === 'blocked');
  const modelId = t.status === 'done' ? null : (t.launchedModel || t.model) ?? null;
  const provider = modelId && modelId !== 'auto' && modelId !== 'default' ? (models?.models.find((m) => m.id === modelId)?.provider ?? guessProvider(modelId)) : null;
  const alert = (t.blockedReason || t.escalation) && t.blockedReason !== t.dormant ? (t.blockedReason ?? t.escalation) : null;
  return (
    <article
      data-task-number={t.number}
      className={`board-card compact${t.phaseStatus === 'blocked' ? ' blocked' : ''}${t.dormant ? ' dormant' : ''}${dragOver ? ' drop-target' : ''}${dragging ? ' dragging' : ''}${focused ? ' focused' : ''}`}
      {...dragProps(t, movable && busy === null)}
      onClick={cardClick(t)}
    >
      <div className="bc-head">
        {movable ? (
          <PriorityChip
            task={t}
            disabled={busy !== null}
            onSet={(level) => void setPriority(t.id, level, null)}
          />
        ) : (
          t.priority &&
          t.priority !== 'normal' && <span className={`chip tiny prio prio-${t.priority}`}>{PRIORITIES.find((p) => p.value === t.priority)?.label}</span>
        )}
        {stageChip && <span className={`chip tiny stage-${t.status}`}>{STATUS_LABEL[t.status]}</span>}
        {t.phaseStatus && !frozen && (
          <span
            className={`chip tiny phase-${t.phaseStatus}`}
            title={t.phaseAgeSecs !== null ? `${PHASE_TEXT[t.phaseStatus] ?? t.phaseStatus} · ${age(t.phaseAgeSecs)}` : undefined}
          >
            {PHASE_TEXT[t.phaseStatus] ?? t.phaseStatus}
          </span>
        )}
        {frozen && <span className="chip tiny frozen">{t.curator ? 'делает куратор' : 'заморожена'}</span>}
        {externalSource(t.source) && (
          <span
            className="chip tiny muted"
            title="Заведена внешним агентом (MCP по токену из «Настройки → Внешние агенты»)"
          >
            от {externalSource(t.source)}
          </span>
        )}
        <strong
          className="board-card-title bc-title"
          title={t.title}
        >
          {t.number ? <span className="bc-num">#{t.number}</span> : null} {t.title}
        </strong>
      </div>
      {t.description && (
        <p
          className="board-card-desc bc-desc"
          title={t.description}
        >
          {t.description}
        </p>
      )}
      <QualityLine t={t} />
      <SchedLine t={t} />
      <div className="bc-meta">
        <BudgetChip t={t} />
        {modelId && (
          <span
            className="bc-model"
            title={`Модель: ${modelName(modelId, models)}${t.launchedModel ? ' (запущен)' : ''}`}
          >
            <span className={`bc-dot mp-p-${provider ?? 'claude'}`} />
            {modelName(modelId, models).replace(/^Claude Code по умолчанию$/, 'по умолч.')}
          </span>
        )}
        {t.failoverPause && t.status !== 'done' && (
          <span
            className="chip tiny warn bc-failover"
            title={`Своя модель недоступна, а модели не слабее нет — задача ждёт и продолжит сама: ${t.failoverPause}`}
          >
            пауза: нет равной модели
          </span>
        )}
        {t.failoverReason && t.status !== 'done' && (
          <span
            className="chip tiny warn bc-failover"
            title={`Переключено автоматически: ${t.failoverReason}. Вернётся на свою модель, когда она снова будет доступна.`}
          >
            переключено ({t.failoverReason})
          </span>
        )}
        {t.branch && (
          <code
            className="bname"
            title={t.branch}
          >
            {t.branch.replace(/^task\/[0-9a-f]{8}-/, '').slice(0, 18)}
          </code>
        )}
        {t.readonly && <span title="Агент agtx ещё работает: ведите задачу на доске agtx">из agtx</span>}
        {t.agtxRef && <span title={`Пришла из agtx: ${t.agtxRef}`}>agtx {t.agtxRef.slice(0, 8)}</span>}
        {!t.depsSatisfied && t.status !== 'done' && <span className="warn">ждёт зависимостей</span>}
        <RedmineCardChips
          board={data}
          task={t}
        />
        <RedmineLinkHint
          rb={rb}
          board={data}
          task={t}
        />
        {t.prUrl && (
          <a
            href={t.prUrl}
            target="_blank"
            rel="noreferrer"
            className="link-small"
          >
            PR #{t.prNumber}
          </a>
        )}
        {t.updatedAt && <span className="bc-age">{relativeTime(t.updatedAt)}</span>}
      </div>
      <TaskProgress
        status={t.status}
        progress={progress}
      />
      {t.planLine && (
        <p
          className="board-card-plan small muted"
          title={`План агента: ${t.planLine}`}
        >
          {t.planLine}
        </p>
      )}
      {alert && (
        <p
          className="board-card-alert bc-line"
          title={alert}
        >
          {alert}
        </p>
      )}
      {t.dormant && !frozen && <p className="board-card-dormant small bc-line">Стоит: {t.dormant}</p>}
      <div className="bc-actions">
        {primary && (
          <button
            className={`btn small${primary.primary ? ' primary' : ''}`}
            disabled={busy !== null || !data}
            onClick={() => runAction(t, primary)}
          >
            {busy === `${t.id}:${primary.action}` && <span className="spinner small" />}
            {primary.label}
          </button>
        )}
        {!t.readonly && <TaskChatButton target={chatTarget(t)} />}
        <span className="grow" />
        <details className="bc-more">
          <summary
            className="icon-btn"
            title="Ещё действия и подробности"
            aria-label="Ещё"
          >
            ⋯
          </summary>
          <div
            className="bc-menu"
            onClick={(e) => {
              if ((e.target as Element).closest('.menu-item')) (e.currentTarget.parentElement as HTMLDetailsElement).open = false;
            }}
          >
            {rest.map((a) => (
              <button
                key={a.action}
                className="menu-item"
                disabled={busy !== null || !data}
                onClick={() => runAction(t, a)}
              >
                {a.label}
              </button>
            ))}
            {!t.readonly && t.status === 'review' && (
              <button
                className="menu-item"
                onClick={() => setDiffOf(t)}
              >
                Дифф
              </button>
            )}
            {t.status !== 'backlog' && (
              <button
                className="menu-item"
                onClick={() => setStatsOf(t)}
              >
                Статистика задачи
              </button>
            )}
            {!t.readonly && t.status === 'review' && data?.gitPolicy !== 'ask' && !t.prUrl && (
              <button
                className="menu-item"
                disabled={busy !== null}
                onClick={() => void call(`${t.id}:pr`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/pr`, { json: {} }), 'PR открыт')}
              >
                PR: запушить и открыть
              </button>
            )}
            {stop && (
              <button
                className="menu-item"
                disabled={busy !== null}
                onClick={() => void call(`${t.id}:cancel`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/cancel`, { json: {} }), 'Агент остановлен')}
              >
                Стоп: прервать агента
              </button>
            )}
            {movable && (
              <button
                className="menu-item"
                disabled={busy !== null}
                onClick={() => void freeze(t, !frozen)}
              >
                {frozen ? (t.curator ? 'Вернуть агенту' : 'Разморозить') : 'Заморозить'}
              </button>
            )}
            {movable && (
              <span className="menu-row">
                <button
                  className="menu-item"
                  disabled={busy !== null || !up}
                  onClick={() => up && void setPriority(t.id, up.level, up.before)}
                >
                  ↑ выше
                </button>
                <button
                  className="menu-item"
                  disabled={busy !== null || !down}
                  onClick={() => down && void setPriority(t.id, down.level, down.before)}
                >
                  ↓ ниже
                </button>
              </span>
            )}
            {t.status === 'backlog' && (
              <button
                className="menu-item danger"
                disabled={busy !== null}
                onClick={() => {
                  if (confirm(`Удалить задачу «${t.title}» с доски?`)) {
                    void call(`${t.id}:delete`, () => api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}`, { method: 'DELETE' }), 'Задача удалена');
                  }
                }}
              >
                Удалить из Backlog
              </button>
            )}
            {data?.models && t.status !== 'done' && (
              <div className="bc-menu-block">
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
              </div>
            )}
            {t.peers && Object.keys(t.peers).length > 0 && (
              <div className="bc-menu-block small muted">
                Связь: {Object.entries(t.peers).map(([id, m]) => `${id} (${m === 'message' ? 'переписка' : 'чтение'})`).join(', ')}
              </div>
            )}
            {t.source === 'curator' && <div className="bc-menu-block small muted">Заведена куратором</div>}
            {externalSource(t.source) && <div className="bc-menu-block small muted">Заведена внешним агентом «{externalSource(t.source)}»</div>}
          </div>
        </details>
      </div>
      {t.lastReport && (
        <details className="board-card-report">
          <summary className="small muted">Итог агента</summary>
          <p className="small">{t.lastReport}</p>
        </details>
      )}
    </article>
  );
});
