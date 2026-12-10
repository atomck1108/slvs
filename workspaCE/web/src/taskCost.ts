// Траты агентов на задачу: чип в шапке страницы задачи и разбивка в карточке «Траты и бюджет»
// (`Budget.tsx`; тест: taskCost.test.ts). Данные — `board/budget.rs` (задача доски) или `task_cost.rs`
// (задача Redmine и другие задачи страницы задач: чаты, их субагенты, задачи доски из той же задачи).
import { fmtNumber, t, tMap } from './i18n/index.ts';

export function usd(x: number): string {
  if (!Number.isFinite(x)) return '—';
  if (x >= 10) return `$${x.toFixed(0)}`;
  if (x >= 0.995 || x === 0) return `$${x.toFixed(2).replace(/\.00$/, '')}`;
  return `$${x.toFixed(2)}`;
}

export function rub(x: number, rate: number | null | undefined): string {
  return rate ? ` ≈ ${fmtNumber(Math.round(x * rate))} ₽` : '';
}

/** Точность суммы: нет суммы / вся точная / вся оценка / часть точная. */
function accuracyKind(cost: number, exact: number): 'none' | 'exact' | 'estimate' | 'mixed' {
  if (cost <= 0) return 'none';
  if (exact >= cost - 1e-9) return 'exact';
  if (exact <= 1e-9) return 'estimate';
  return 'mixed';
}

/** «точно» / «оценка» / «точно $x + оценка». */
export function accuracy(cost: number, exact: number): string {
  const k = accuracyKind(cost, exact);
  if (k === 'none') return '';
  if (k === 'exact') return t('stats.cost.exact');
  if (k === 'estimate') return t('stats.cost.estimate');
  return t('stats.cost.mixed', { exact: usd(exact) });
}

/** Строка разбивки: этап (или чат), подпись, модель, ходы, $. */
export interface CostRow {
  phase: string;
  label?: string;
  model: string;
  turns: number;
  cost: number;
  exact: number;
  unpriced: number;
}

/** Общее у ответа бюджета задачи доски и `/api/task-cost`. */
export interface CostData {
  spent: number;
  exact: number;
  unpriced: number;
  turns: number;
  usdRub: number | null;
  breakdown?: CostRow[];
  /** Задача доски: чаты владельца о задаче (не входят в `spent` агентов и бюджет). */
  chatSpent?: number;
  chatTurns?: number;
  chatUnpriced?: number;
}

export interface CostTotals {
  spent: number;
  exact: number;
  unpriced: number;
  turns: number;
  rate: number | null;
}

export function costTotals(v: CostData): CostTotals {
  return {
    spent: v.spent + (v.chatSpent ?? 0),
    exact: v.exact,
    unpriced: v.unpriced + (v.chatUnpriced ?? 0),
    turns: v.turns + (v.chatTurns ?? 0),
    rate: v.usdRub,
  };
}

/** Сумма точная: вся — настоящая стоимость провайдера и ходов без цены нет. */
export function isExact(t: CostTotals): boolean {
  return t.spent > 0 && t.unpriced === 0 && t.exact >= t.spent - 1e-9;
}

/** Чип в шапке: «≈ $1.24 · ~₽115», «$0» до работы, «$0 · нет данных», когда ходов не нашлось вовсе. */
export function costChipText(c: CostTotals, opts: { noDataHint?: boolean } = {}): string {
  if (c.turns === 0) return opts.noDataHint ? t('stats.cost.noData') : '$0';
  const sum = `${isExact(c) ? '' : '≈ '}${usd(c.spent)}`;
  return c.rate && c.spent > 0 ? `${sum} · ~₽${fmtNumber(Math.round(c.spent * c.rate))}` : sum;
}

/** Подсказка чипа: ходы, точно или оценка, ходы без цены. */
export function costTooltip(c: CostTotals): string {
  if (c.turns === 0) return t('stats.cost.tip.none');
  const lines = [t('stats.cost.tip.head', { n: c.turns })];
  const kind = accuracyKind(c.spent, c.exact);
  if (kind === 'exact') lines.push(t('stats.cost.tip.exact'));
  else if (kind === 'estimate') lines.push(t('stats.cost.tip.estimate'));
  else if (kind === 'mixed') lines.push(t('stats.cost.tip.mixed', { acc: accuracy(c.spent, c.exact) }));
  if (c.unpriced > 0) lines.push(t('stats.cost.tip.unpriced', { n: c.unpriced }));
  lines.push(t('stats.cost.tip.more'));
  return lines.join('\n');
}

export const PHASE_LABEL: Record<string, string> = tMap({
  planning: 'stats.phase.planning',
  running: 'stats.phase.running',
  rework: 'stats.phase.rework',
  review: 'stats.phase.review',
  gate: 'stats.phase.gate',
  chat: 'stats.phase.chat',
  subagent: 'stats.phase.subagent',
  restart: 'stats.phase.restart',
  recover: 'stats.phase.recover',
});

/** Подпись строки: «Работа», «Чат «Сделать с Claude»», «Работа · доска #12». */
export function rowLabel(r: CostRow): string {
  const p = PHASE_LABEL[r.phase] ?? r.phase;
  if (!r.label) return p;
  return r.phase === 'chat' || r.phase === 'subagent' ? `${p} «${r.label}»` : `${p} · ${r.label}`;
}

/** Сколько строк видно до «ещё N». */
export const ROWS_SHOWN = 5;

/** Строки по убыванию $, затем ходов; свёрнуты — первые `ROWS_SHOWN` (если строк больше шести). */
export function costRows(rows: CostRow[], expanded: boolean): { shown: CostRow[]; hidden: number } {
  const sorted = [...rows].sort((a, b) => b.cost - a.cost || b.turns - a.turns);
  if (expanded || sorted.length <= ROWS_SHOWN + 1) return { shown: sorted, hidden: 0 };
  return { shown: sorted.slice(0, ROWS_SHOWN), hidden: sorted.length - ROWS_SHOWN };
}
