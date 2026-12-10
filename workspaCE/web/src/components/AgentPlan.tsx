import { memo, useEffect, useRef, useState } from 'react';
import type { BoardMark } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import {
  STATUS_LABEL,
  STATUS_MARK,
  addStep,
  contextLabel,
  isActive,
  memoryQuery,
  moveStep,
  openByDefault,
  openKey,
  planRows,
  planSummary,
  readOpen,
  setStatus,
  writeOpen,
  type AgentMemoryView,
  type PlanStep,
  type StepStatus,
} from '../agentPlan.ts';
import { ext } from '../ext.ts';
import { fmtDate, t, useLang } from '../i18n/index.ts';
import { afterTyping } from '../typing.ts';
import { useVisibleInterval } from '../useVisibleInterval.ts';

const STATUSES: StepStatus[] = ['doing', 'todo', 'waiting', 'paused', 'done', 'dropped'];

/** Строка плана с сервера начинается с «План: » (для английского языка — «Plan: »): префикс убираем. */
const stripPlanPrefix = (line: string): string => line.replace(/^(План|Plan): /, ''); // i18n-ok: prefix of the server line

/**
 * «План куратора» (агента задачи или обычного чата — `chatKey`) под шапкой чата: строка
 * «План: 2/5 · …», состояние активного режима, контекст и сжатие; развёрнуто — план (правка,
 * порядок), открытые вопросы владельцу и записи (`curator-state.md`).
 */
export const AgentPlan = memo(function AgentPlan({ projectId, taskId, chatKey }: { projectId: string; taskId?: string | null; chatKey?: string | null }) {
  useLang();
  const [tick, setTick] = useState(0);
  // Обновления по событиям и таймеру ждут конца ввода в чат: запрос, рендер плана и кадр — не во время набора.
  const deferKey = useRef({});
  const bump = () => afterTyping(deferKey.current, () => setTick((t) => t + 1));
  const chat = !taskId && chatKey ? chatKey : null;
  // Ручной выбор: у агента задачи и чата помнится в localStorage, у куратора — до перезагрузки.
  const key = taskId ? openKey(projectId, taskId) : chat ? openKey(projectId, `chat:${chat}`) : null;
  const [manual, setManual] = useState<{ key: string | null; open: boolean | null }>(() => ({ key, open: key ? readOpen(key) : null }));
  const chosen = manual.key === key ? manual.open : key ? readOpen(key) : null;
  const [error, setError] = useState<string | null>(null);
  const url = `/api/p/${projectId}/board/memory${memoryQuery(taskId, chat)}`;
  const view = useApi<AgentMemoryView>(url, tick);
  useDeskEvents((e) => {
    if (e.type === 'board-changed' && e.project === projectId) bump();
  });
  // Контекст растёт с каждым ходом: свежий процент раз в 15 с.
  useVisibleInterval(bump, 15000);
  const v = view.data;
  const curator = !taskId && !chat;
  // Агент задачи и чат: короткий план (меньше 5 пунктов) развёрнут сам; куратор — свёрнут.
  const open = chosen ?? (!curator && openByDefault(v));
  const setOpen = (next: boolean) => {
    setManual({ key, open: next });
    if (key) writeOpen(key, next);
  };
  const post = async (path: string, json: unknown = {}) => {
    setError(null);
    try {
      const r = await api<AgentMemoryView & { sessionId?: string }>(`/api/p/${projectId}/board/${path}`, { json });
      setTick((t) => t + 1);
      return r;
    } catch (e) {
      setError(errorText(e));
      return null;
    }
  };
  const ctx = contextLabel(v?.context);
  const auto = v?.autopilot;
  return (
    <div className={`agent-plan${open ? ' open' : ''}`}>
      <div className="agent-plan-bar">
        <button
          className="btn small ghost agent-plan-toggle"
          onClick={() => setOpen(!open)}
          aria-expanded={open}
          title={
            curator
              ? t('board.agentPlan.curatorTitle')
              : chat
                ? t('board.agentPlan.chatTitle')
                : t('board.agentPlan.taskTitle')
          }
        >
          {open ? '▾' : '▸'} <span className="ellipsis">{planSummary(v)}</span>
        </button>
        {auto && curator && (
          <span
            className={`agent-plan-chip auto-${auto.kind}`}
            title={`${t('board.agentPlan.autoMode', { text: auto.text })}${auto.dayTurns ? `\n${t('board.agentPlan.dayTurns', { n: auto.dayTurns })}` : ''}`}
          >
            {auto.kind === 'active' ? auto.text : auto.kind === 'paused' ? t('board.agentPlan.paused') : auto.text}
          </span>
        )}
        {ctx && (
          <span
            className="agent-plan-chip ctx-chip"
            title={`${ctx}\n${t('board.agentPlan.contextTitle', { tokens: v?.context?.tokens ?? '?', window: v?.context?.window ?? '?', n: v?.context?.compactions ?? 0 })}`}
          >
            {v?.context?.percent} %
          </span>
        )}
        {!curator && taskId && (
          <>
            <button
              className="btn small ghost"
              onClick={() => void post(`tasks/${encodeURIComponent(taskId)}/compact`)}
              title={t('board.agentPlan.compactAgentTitle')}
              aria-label={t('board.agentPlan.compactNow')}
            >
              {t('board.agentPlan.compact')}
            </button>
          </>
        )}
        {curator && (
          <>
            <button
              className="btn small ghost"
              onClick={() => void post('curator/pause', { paused: !auto?.paused })}
              title={auto?.paused ? t('board.agentPlan.resumeTitle') : t('board.agentPlan.pauseTitle')}
              aria-label={auto?.paused ? t('board.agentPlan.resume') : t('board.agentPlan.pause')}
            >
              {auto?.paused ? '▶' : '⏸'}
              <span className="wide-label">{auto?.paused ? ` ${t('board.agentPlan.resumeLower')}` : ` ${t('board.agentPlan.pauseLower')}`}</span>
            </button>
            <button
              className="btn small ghost"
              onClick={() => void post('curator/compact')}
              title={t('board.agentPlan.compactTitle')}
              aria-label={t('board.agentPlan.compactNow')}
            >
              {t('board.agentPlan.compact')}
            </button>
          </>
        )}
      </div>
      {error && <div className="error small">{error}</div>}
      {open && v && (
        <PlanEditor
          projectId={projectId}
          taskId={taskId ?? null}
          chatKey={chat}
          view={v}
          onSaved={() => setTick((t) => t + 1)}
          onError={setError}
        />
      )}
    </div>
  );
});

function when(iso?: string | null): string {
  if (!iso) return '';
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? '' : fmtDate(d, { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' });
}

function PlanEditor({
  projectId,
  taskId,
  chatKey,
  view,
  onSaved,
  onError,
}: {
  projectId: string;
  taskId: string | null;
  chatKey: string | null;
  view: AgentMemoryView;
  onSaved: () => void;
  onError: (e: string | null) => void;
}) {
  const [steps, setSteps] = useState<PlanStep[]>(view.plan.steps);
  const [goal, setGoal] = useState(view.plan.goal);
  const [state, setState] = useState(view.state);
  const [draft, setDraft] = useState('');
  const [answers, setAnswers] = useState<Record<number, string>>({});
  const [dirty, setDirty] = useState(false);
  const [stateDirty, setStateDirty] = useState(false);
  // Свежие данные с сервера, пока владелец ничего не правит.
  useEffect(() => {
    if (!dirty) {
      setSteps(view.plan.steps);
      setGoal(view.plan.goal);
    }
    if (!stateDirty) setState(view.state);
  }, [view, dirty, stateDirty]);
  const edit = (next: PlanStep[]) => {
    setSteps(next);
    setDirty(true);
  };
  const save = async (json: Record<string, unknown>) => {
    onError(null);
    try {
      await api(`/api/p/${projectId}/board/memory`, { json: { task: taskId, chat: chatKey, ...json } });
      onSaved();
      return true;
    } catch (e) {
      onError(errorText(e));
      return false;
    }
  };
  const active = steps.filter(isActive).length;
  return (
    <div className="agent-plan-body">
      <label className="small muted">
        {t('board.agentPlan.goal')}
        <input
          value={goal}
          onChange={(e) => {
            setGoal(e.target.value);
            setDirty(true);
          }}
          placeholder={t('board.agentPlan.goalPlaceholder')}
        />
      </label>
      <ol className="agent-plan-steps">
        {steps.map((s, i) => (
          <li
            key={`${s.id}-${i}`}
            className={`step-${s.status}`}
          >
            <span
              className="step-mark"
              title={STATUS_LABEL[s.status]}
            >
              {STATUS_MARK[s.status]}
            </span>
            <input
              className="step-text"
              value={s.text}
              onChange={(e) => edit(steps.map((x, j) => (j === i ? { ...x, text: e.target.value } : x)))}
            />
            <select
              value={s.status}
              onChange={(e) => edit(setStatus(steps, s.id, e.target.value as StepStatus))}
              aria-label={t('board.agentPlan.stepStatus')}
            >
              {STATUSES.map((st) => (
                <option
                  key={st}
                  value={st}
                >
                  {STATUS_MARK[st]} {STATUS_LABEL[st]}
                </option>
              ))}
            </select>
            <button
              className="icon-btn"
              onClick={() => edit(moveStep(steps, i, i - 1))}
              disabled={i === 0}
              aria-label={t('board.agentPlan.up')}
            >
              ↑
            </button>
            <button
              className="icon-btn"
              onClick={() => edit(moveStep(steps, i, i + 1))}
              disabled={i === steps.length - 1}
              aria-label={t('board.agentPlan.down')}
            >
              ↓
            </button>
            <button
              className="icon-btn"
              onClick={() => edit(steps.filter((_, j) => j !== i))}
              aria-label={t('board.agentPlan.removeStep')}
            >
              ×
            </button>
            {(s.note || s.question || s.answer) && (
              <div className="step-note muted small">
                {s.question && <>{t('board.agentPlan.question', { text: s.question })} </>}
                {s.answer && <>· {t('board.agentPlan.answer', { text: s.answer })} </>}
                {s.note && !s.answer && s.note}
              </div>
            )}
          </li>
        ))}
      </ol>
      <div className="agent-plan-add">
        <input
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={t('board.agentPlan.newStepPlaceholder')}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              edit(addStep(steps, draft));
              setDraft('');
            }
          }}
        />
        <button
          className="btn small"
          onClick={() => {
            edit(addStep(steps, draft));
            setDraft('');
          }}
        >
          {t('common.add')}
        </button>
        <span className="muted small">
          {t('board.agentPlan.activeOf', { n: active, cap: view.cap })}
        </span>
        {dirty && (
          <button
            className="btn small primary"
            onClick={() => void save({ plan: { ...view.plan, goal, steps } }).then((ok) => ok && setDirty(false))}
          >
            {t('board.agentPlan.savePlan')}
          </button>
        )}
      </div>
      {(view.plan.archive?.length ?? 0) > 0 && (
        <details className="agent-plan-archive small">
          <summary className="muted">{t('board.agentPlan.doneCount', { n: view.plan.archive!.length })}</summary>
          <ol>
            {[...view.plan.archive!].reverse().map((s) => (
              <li
                key={s.id}
                className="muted"
              >
                ✓ {s.text}
              </li>
            ))}
          </ol>
          <button
            className="btn small"
            onClick={() => void save({ plan: { ...view.plan, goal, steps, archive: [] } }).then((ok) => ok && setDirty(false))}
          >
            {t('board.agentPlan.clearDone')}
          </button>
        </details>
      )}
      {view.questions.length > 0 && (
        <div className="agent-plan-questions">
          <strong className="small">{t('board.agentPlan.ownerQuestions')}</strong>
          {view.questions.map((q) => (
            <div
              key={q.item}
              className="agent-plan-question"
            >
              <span className="small">
                [{q.item}] {q.text}: <em>{q.question ?? t('board.agentPlan.waitingForYou')}</em>
              </span>
              <input
                value={answers[q.item] ?? ''}
                onChange={(e) => setAnswers({ ...answers, [q.item]: e.target.value })}
                placeholder={t('board.agentPlan.answerPlaceholder')}
              />
              <button
                className="btn small"
                disabled={!answers[q.item]?.trim()}
                onClick={() =>
                  void api(`/api/p/${projectId}/board/memory/answer`, { json: { item: q.item, text: answers[q.item], chat: chatKey } })
                    .then(() => {
                      setAnswers({ ...answers, [q.item]: '' });
                      onSaved();
                    })
                    .catch((e: unknown) => onError(errorText(e)))
                }
              >
                {t('board.agentPlan.reply')}
              </button>
            </div>
          ))}
        </div>
      )}
      <details className="agent-plan-state">
        <summary className="small">
          {t('board.agentPlan.records')}
          {view.stateUpdatedAt ? ` · ${t('board.agentPlan.recordsUpdated', { when: when(view.stateUpdatedAt) })}${view.stateUpdatedBy ? ` (${view.stateUpdatedBy})` : ''}` : ''}
          {view.checkpointError ? ` · ${t('board.agentPlan.checkpointFailed', { error: view.checkpointError })}` : ''}
        </summary>
        <textarea
          value={state}
          rows={12}
          onChange={(e) => {
            setState(e.target.value);
            setStateDirty(true);
          }}
        />
        {stateDirty && (
          <button
            className="btn small primary"
            onClick={() => void save({ state }).then((ok) => ok && setStateDirty(false))}
          >
            {t('board.agentPlan.saveRecords')}
          </button>
        )}
      </details>
      {view.pendingHandoff.length > 0 && <div className="muted small">{t('board.agentPlan.handoff', { items: view.pendingHandoff.join('; ') })}</div>}
    </div>
  );
}

/** План агента задачи (или ассистента чата задачи — `chatKey`) на странице задачи: только чтение
 * (править — в чате). План чата без пунктов не показывается. */
export function TaskPlanCard({
  projectId,
  taskId = null,
  chatKey = null,
  tick,
  mark = null,
}: {
  projectId: string;
  taskId?: string | null;
  chatKey?: string | null;
  tick: number;
  mark?: BoardMark | null;
}) {
  useLang();
  const [own, setOwn] = useState(0);
  const view = useApi<AgentMemoryView>(`/api/p/${projectId}/board/memory${memoryQuery(taskId, chatKey)}`, tick + own);
  useDeskEvents((e) => {
    if (e.type === 'board-changed' && e.project === projectId) setOwn((t) => t + 1);
  });
  const v = view.data;
  if (!v) return null;
  const { done, active } = planRows(v.plan);
  if (!taskId && done.length === 0 && active.length === 0) return null;
  return (
    <section className="card task-plan-card">
      <h2 className="card-title">
        {taskId ? t('board.agentPlan.cardAgent') : t('board.agentPlan.cardAssistant')}
        {v.line ? <span className="muted small task-plan-line"> {stripPlanPrefix(v.line)}</span> : null}
      </h2>
      {v.plan.goal.trim() && <p className="small">{t('board.agentPlan.goalLine', { goal: v.plan.goal })}</p>}
      {taskId && ext.TaskPlanExtra && <ext.TaskPlanExtra projectId={projectId} taskId={taskId} view={v} mark={mark} onSaved={() => setOwn((t) => t + 1)} />}
      {done.length === 0 && active.length === 0 ? (
        <p className="muted small">{t('board.agentPlan.empty')}</p>
      ) : (
        <>
          {done.length > 0 && (
            <details className="agent-plan-archive small">
              <summary className="muted">{t('board.agentPlan.doneCount', { n: done.length })}</summary>
              <ol className="agent-plan-steps">
                {done.map((s) => (
                  <li
                    key={s.id}
                    className="step-done"
                  >
                    <span className="step-mark">{STATUS_MARK.done}</span>
                    <span className="step-text">
                      {s.text}
                      {ext.planStepExtra?.(s, 'done')}
                    </span>
                  </li>
                ))}
              </ol>
            </details>
          )}
          <ol className="agent-plan-steps">
            {active.map((s) => (
              <li
                key={s.id}
                className={`step-${s.status}`}
                title={STATUS_LABEL[s.status]}
              >
                <span className="step-mark">{STATUS_MARK[s.status]}</span>
                <span className="step-text">
                  {s.text}
                  {ext.planStepExtra?.(s, 'active')}
                  {s.note && <span className="step-note muted small"> — {s.note}</span>}
                  {s.status === 'waiting' && s.question && <span className="step-note small"> {t('board.agentPlan.questionLine', { text: s.question })}</span>}
                </span>
              </li>
            ))}
          </ol>
          {!taskId && <p className="muted small">{t('board.agentPlan.editInChat')}</p>}
          {v.plan.updatedBy === 'board' && <p className="muted small">{t('board.agentPlan.composedByBoard')}</p>}
        </>
      )}
    </section>
  );
}
