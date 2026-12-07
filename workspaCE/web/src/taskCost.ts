// Траты агентов на задачу: чип в шапке страницы задачи и разбивка в карточке «Траты и бюджет»
// (`Budget.tsx`; тест: taskCost.test.ts). Данные — `board/budget.rs` (задача доски) или `task_cost.rs`
// (задача Redmine и другие задачи страницы задач: чаты, их субагенты, задачи доски из той же задачи).
import { plural } from './format.ts';

export function usd(x: number): string {
  if (!Number.isFinite(x)) return '—';
  if (x >= 10) return `$${x.toFixed(0)}`;
  if (x >= 0.995 || x === 0) return `$${x.toFixed(2).replace(/\.00$/, '')}`;
  return `$${x.toFixed(2)}`;
}

export function rub(x: number, rate: number | null | undefined): string {
  return rate ? ` ≈ ${Math.round(x * rate).toLocaleString('ru')} ₽` : '';
}

/** «точно» / «оценка» / «точно $x + оценка». */
export function accuracy(cost: number, exact: number): string {
  if (cost <= 0) return '';
  if (exact >= cost - 1e-9) return 'точно';
  if (exact <= 1e-9) return 'оценка';
  return `точно ${usd(exact)} + оценка`;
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
export function costChipText(t: CostTotals, opts: { noDataHint?: boolean } = {}): string {
  if (t.turns === 0) return opts.noDataHint ? '$0 · нет данных' : '$0';
  const sum = `${isExact(t) ? '' : '≈ '}${usd(t.spent)}`;
  return t.rate && t.spent > 0 ? `${sum} · ~₽${Math.round(t.spent * t.rate).toLocaleString('ru')}` : sum;
}

/** Подсказка чипа: ходы, точно или оценка, ходы без цены. */
export function costTooltip(t: CostTotals): string {
  if (t.turns === 0) return 'Трат агентов по задаче пока нет: ни одного хода модели не найдено. Нажми — подробности.';
  const lines = [`Траты агентов на задачу: ${plural(t.turns, 'ход', 'хода', 'ходов')} модели`];
  const acc = accuracy(t.spent, t.exact);
  if (acc === 'точно') lines.push('точно: настоящая стоимость провайдера');
  else if (acc === 'оценка') lines.push('оценка: токены × «Цены моделей»');
  else if (acc) lines.push(`${acc} (токены × «Цены моделей»)`);
  if (t.unpriced > 0) lines.push(`${plural(t.unpriced, 'ход', 'хода', 'ходов')} без цены — в сумму не вошли (модели нет в «Ценах моделей»)`);
  lines.push('Нажми — подробности');
  return lines.join('\n');
}

export const PHASE_LABEL: Record<string, string> = {
  planning: 'Планирование',
  running: 'Работа',
  rework: 'Доработка',
  review: 'Ревью',
  gate: 'Проверка: ревьюер',
  chat: 'Чат',
  subagent: 'Субагенты',
  restart: 'Перезапуск',
  recover: 'Подъём',
};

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
