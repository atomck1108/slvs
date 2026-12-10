import { useEffect, useState } from 'react';
import type { AgtxTask } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { t } from '../i18n/index.ts';
import { accuracy, costChipText, costRows, costTooltip, costTotals, rowLabel, rub, usd, type CostData, type CostRow } from '../taskCost.ts';
import './Budget.css';

export { accuracy, rub, usd };

/**
 * Бюджет и траты задачи (`board/budget.rs`, `task_cost.rs`): «$1.20 / $3» на карточке доски, чип трат
 * в шапке страницы задачи, карточка «Траты и бюджет» с разбивкой по этапам и моделям, правка бюджета,
 * кнопки «продолжить / остановить», когда задача встала по бюджету. Деньги — в $; при курсе из «Цены
 * моделей» — ещё и ₽.
 */

/** Уровень: обычный, предупреждение (warnPct), сверх (pausePct). */
function level(spent: number, budget: number, warn = 80, pause = 100): 'ok' | 'warn' | 'over' {
  const pct = budget > 0 ? (spent / budget) * 100 : 0;
  return pct >= pause ? 'over' : pct >= warn ? 'warn' : 'ok';
}

/** Карточка доски: «$1.20 / $3» и тонкая полоса; без бюджета — блёклое «≈ $0.40», если уже тратила. */
export function BudgetChip({ t: task }: { t: AgtxTask }) {
  if (task.budget == null) {
    if (!task.spent || task.spent <= 0) return null;
    return (
      <span
        className="bud-chip bud-spent"
        title={t('stats.budget.chipSpent', { sum: usd(task.spent) })}
      >
        ≈ {usd(task.spent)}
      </span>
    );
  }
  const spent = task.spent ?? 0;
  const lv = task.budgetPaused ? 'over' : level(spent, task.budget);
  const pct = Math.min(100, task.budget > 0 ? (spent / task.budget) * 100 : 0);
  return (
    <span
      className={`bud-chip bud-${lv}`}
      title={t('stats.budget.chipTitle', { spent: usd(spent), budget: usd(task.budget), pct: Math.round(pct) }) + (task.budgetPaused ? t('stats.budget.chipPaused') : '')}
    >
      {usd(spent)} / {usd(task.budget)}
      <span
        className="bud-mini"
        aria-hidden
      >
        <span style={{ width: `${pct}%` }} />
      </span>
    </span>
  );
}

export interface BudgetView extends CostData {
  id: string;
  budget: number | null;
  size: string | null;
  warnPct: number;
  pausePct: number;
  paused: boolean;
  raise: number | null;
  estimate: number | null;
  estimateWhy: string | null;
  defaultBudget: number | null;
}

/** Ответ `/api/task-cost`: задача Redmine и другие задачи страницы задач вне доски. */
export interface TaskCostView extends CostData {
  key: string;
  sessions: number;
  board: { project: string; id: string; number: number; spent: number }[];
}

/** Один запрос на страницу: чип в шапке и карточка берут данные отсюда; обновляется с `tick`. */
export function useTaskBudget(projectId: string, taskId: string | null, tick: number) {
  const url = taskId ? `/api/p/${projectId}/board/tasks/${encodeURIComponent(taskId)}/budget` : null;
  const { data, reload } = useApi<BudgetView>(url, tick);
  return { url: url ?? '', data, reload };
}

/** Траты задачи вне доски (`key` — номер Redmine, `issue:12`, `bug:3` …). */
export function useTaskCost(key: string | null, projectId: string | null, tick: number) {
  const url = key ? `/api/task-cost?key=${encodeURIComponent(key)}${projectId ? `&project=${encodeURIComponent(projectId)}` : ''}` : null;
  return useApi<TaskCostView>(url, tick).data;
}

/** Id карточки трат на странице: к ней ведёт чип в шапке. */
export const COST_CARD_ID = 'task-cost-card';

export function scrollToCostCard() {
  // Карточка могла только что появиться (переключили вкладку): ждём кадр.
  requestAnimationFrame(() => document.getElementById(COST_CARD_ID)?.scrollIntoView({ behavior: 'smooth', block: 'start' }));
}

/** Чип трат в шапке страницы задачи (рядом с прогрессом). */
export function TaskCostChip({ data, noDataHint, onOpen }: { data: CostData | null; noDataHint?: boolean; onOpen: () => void }) {
  if (!data) return null;
  const totals = costTotals(data);
  return (
    <button
      type="button"
      className={`cost-chip${totals.turns === 0 ? ' empty' : ''}`}
      title={costTooltip(totals)}
      onClick={onOpen}
    >
      <span className="cost-chip-label">{t('stats.budget.spend')}</span>
      <b>{costChipText(totals, { noDataHint })}</b>
    </button>
  );
}

/** Разбивка трат: этап, модель, ходы, $ (по убыванию; больше шести строк — свёрнуто). */
export function CostBreakdown({ rows }: { rows: CostRow[] }) {
  const [open, setOpen] = useState(false);
  if (rows.length === 0) return null;
  const { shown, hidden } = costRows(rows, open);
  return (
    <div className="cost-breakdown">
      <table className="cost-table">
        <thead>
          <tr>
            <th>{t('stats.budget.col.phase')}</th>
            <th>{t('stats.budget.col.model')}</th>
            <th className="num">{t('stats.budget.col.turns')}</th>
            <th className="num">$</th>
          </tr>
        </thead>
        <tbody>
          {shown.map((r) => (
            <tr key={`${r.phase}:${r.label ?? ''}:${r.model}`}>
              <td>{rowLabel(r)}</td>
              <td className="cost-model">{r.model}</td>
              <td className="num">{r.turns}</td>
              <td
                className="num"
                title={r.unpriced > 0 ? t('stats.budget.unpricedTitle', { n: r.unpriced }) : accuracy(r.cost, r.exact) || undefined}
              >
                {r.unpriced > 0 && r.cost <= 0 ? '—' : usd(r.cost)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {(hidden > 0 || open) && (
        <button
          className="btn ghost small"
          onClick={() => setOpen(!open)}
        >
          {open ? t('stats.budget.collapse') : t('stats.budget.more', { n: hidden })}
        </button>
      )}
    </div>
  );
}

/** Задача вне доски (Redmine, issue, баг): траты чатов «Сделать с Claude», их субагентов и задач доски. */
export function TaskCostCard({ data }: { data: TaskCostView | null }) {
  if (!data) return null;
  const totals = costTotals(data);
  const acc = accuracy(totals.spent, totals.exact);
  return (
    <section
      className="card bud-card"
      id={COST_CARD_ID}
    >
      <div className="bud-head">
        <h3>{t('stats.budget.title')}</h3>
      </div>
      {totals.turns === 0 ? (
        <>
          <p className="bud-sum">
            <b>$0</b>
            <span className="muted">· {t('stats.budget.noSpendData')}</span>
          </p>
          <p className="muted small">
            {data.sessions > 0
              ? t('stats.budget.noTranscripts', { n: data.sessions })
              : t('stats.budget.noChats')}
          </p>
        </>
      ) : (
        <>
          <p className="bud-sum">
            <b>{usd(totals.spent)}</b>
            {totals.rate ? <span className="muted">{rub(totals.spent, totals.rate)}</span> : null}
            {acc && <span className={`chip tiny ${acc === t('stats.cost.exact') ? 'ok' : 'muted'}`}>{acc}</span>}
            <span className="muted small">· {t('stats.budget.sources', { n: data.sessions })}</span>
          </p>
          <CostBreakdown rows={data.breakdown ?? []} />
          {totals.unpriced > 0 && <p className="muted small">{t('stats.budget.unpricedNotIn', { n: totals.unpriced })}</p>}
          <p className="muted small">{t('stats.budget.chatsNote')}</p>
        </>
      )}
    </section>
  );
}

/** Страница задачи доски: траты (агенты и чаты) с разбивкой, потрачено из бюджета, полоса, правка
 * бюджета и размера, оценка по истории. Данные — из `useTaskBudget` (общие с чипом в шапке). */
export function TaskBudgetCard({ view }: { view: ReturnType<typeof useTaskBudget> }) {
  const { url, data, reload } = view;
  const { notify } = useDesk();
  const [edit, setEdit] = useState(false);
  const [budget, setBudget] = useState('');
  const [size, setSize] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (data && !edit) {
      setBudget(data.budget == null ? '' : String(data.budget));
      setSize(data.size ?? '');
    }
  }, [data, edit]);
  if (!data) return null;
  const save = async () => {
    setBusy(true);
    try {
      const b = budget.trim() ? Number(budget.replace(',', '.')) : null;
      await api(url, { json: { budget: b, size } });
      setEdit(false);
      void reload(true);
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  const decide = async (go: boolean) => {
    setBusy(true);
    try {
      await api(`${url}/decide`, { json: { continue: go } });
      notify(go ? t('stats.budget.continued') : t('stats.budget.stopped'), 'ok');
      void reload(true);
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  const lv = data.budget != null ? (data.paused ? 'over' : level(data.spent, data.budget, data.warnPct, data.pausePct)) : 'ok';
  const pct = data.budget ? Math.min(100, (data.spent / data.budget) * 100) : 0;
  const acc = accuracy(data.spent, data.exact);
  const chats = data.chatSpent ?? 0;
  return (
    <section
      className="card bud-card"
      id={COST_CARD_ID}
    >
      <div className="bud-head">
        <h3>{t('stats.budget.title')}</h3>
        {!edit && (
          <button
            className="btn ghost small"
            onClick={() => setEdit(true)}
          >
            {t('common.edit')}
          </button>
        )}
      </div>
      <p className="bud-sum">
        <b>{usd(data.spent)}</b>
        {data.budget != null ? <> {t('stats.budget.of', { sum: usd(data.budget) })}</> : <span className="muted"> · {t('stats.budget.noBudget')}</span>}
        {data.usdRub ? <span className="muted">{rub(data.spent, data.usdRub)}</span> : null}
        {acc && <span className={`chip tiny ${acc === t('stats.cost.exact') ? 'ok' : 'muted'}`}>{acc}</span>}
        {data.size && <span className="chip tiny">{t('stats.budget.size', { size: data.size })}</span>}
      </p>
      {(data.chatTurns ?? 0) > 0 && (
        <p className="muted small">
          {t('stats.budget.agentsPlusChats', { agents: usd(data.spent), chats: usd(chats), total: usd(data.spent + chats) })}
        </p>
      )}
      {data.turns === 0 && !data.chatTurns && <p className="muted small">{t('stats.budget.noAgents')}</p>}
      {data.budget != null && (
        <div
          className={`bud-bar bud-${lv}`}
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(pct)}
          aria-label={t('stats.budget.spentOfBudget')}
        >
          <span style={{ width: `${pct}%` }} />
          <i style={{ left: `${Math.min(100, data.warnPct)}%` }} />
        </div>
      )}
      <CostBreakdown rows={data.breakdown ?? []} />
      {data.unpriced > 0 && <p className="muted small">{t('stats.budget.unpriced', { n: data.unpriced })}</p>}
      {data.estimate != null && (
        <p className="muted small">
          {t('stats.budget.historyEstimate', { sum: usd(data.estimate), why: data.estimateWhy ?? '' })}
        </p>
      )}
      {data.paused && (
        <div className="banner warn bud-paused">
          <span>{t('stats.budget.pausedAsk')}</span>
          <span className="bud-actions">
            <button
              className="btn primary small"
              disabled={busy}
              onClick={() => void decide(true)}
            >
              {t('stats.budget.continue', { sum: usd(data.raise ?? 0) })}
            </button>
            <button
              className="btn ghost small"
              disabled={busy}
              onClick={() => void decide(false)}
            >
              {t('stats.budget.stop')}
            </button>
          </span>
        </div>
      )}
      {edit && (
        <div className="bud-edit">
          <label>
            <span className="small muted">{t('stats.budget.budgetUsd')}</span>
            <input
              type="number"
              min="0"
              step="0.5"
              inputMode="decimal"
              placeholder={t('stats.budget.noBudget')}
              value={budget}
              onChange={(e) => setBudget(e.target.value)}
            />
          </label>
          <label>
            <span className="small muted">{t('stats.budget.sizeLabel')}</span>
            <select
              value={size}
              onChange={(e) => setSize(e.target.value)}
            >
              <option value="">—</option>
              <option value="S">S</option>
              <option value="M">M</option>
              <option value="L">L</option>
            </select>
          </label>
          <span className="bud-actions">
            <button
              className="btn primary small"
              disabled={busy}
              onClick={() => void save()}
            >
              {t('common.save')}
            </button>
            <button
              className="btn ghost small"
              onClick={() => setEdit(false)}
            >
              {t('common.cancel')}
            </button>
          </span>
        </div>
      )}
    </section>
  );
}

/** Поле бюджета в форме новой задачи: пусто — бюджет проекта по умолчанию. */
export function NewTaskBudget({ projectId, value, onChange }: { projectId: string; value: string; onChange: (v: string) => void }) {
  const { data } = useApi<{ estimate: number | null; why: string | null; defaultBudget: number | null; usdRub: number | null }>(`/api/p/${projectId}/board/budget/estimate`);
  return (
    <label className="field">
      <span>{t('stats.budget.budgetUsd')}</span>
      <input
        type="number"
        min="0"
        step="0.5"
        inputMode="decimal"
        placeholder={data?.defaultBudget != null ? t('stats.budget.defaultIs', { sum: usd(data.defaultBudget) }) : t('stats.budget.noBudget')}
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      {data?.estimate != null && (
        <small className="muted">
          {t('stats.budget.usually', { sum: usd(data.estimate), why: data.why ?? '' })}
        </small>
      )}
    </label>
  );
}
