// Траты задачи: чип, подсказка, разбивка (`yarn test`).
import assert from 'node:assert/strict';
import { costChipText, costRows, costTooltip, costTotals, rowLabel, type CostRow } from './taskCost.ts';

const base = { spent: 1.24, exact: 0, unpriced: 0, turns: 7, usdRub: null };

// Чип: оценка — с «≈», курс — рубли, до работы — $0.
assert.equal(costChipText(costTotals(base)), '≈ $1.24');
assert.equal(costChipText(costTotals({ ...base, usdRub: 92.5 })), '≈ $1.24 · ~₽115');
assert.equal(costChipText(costTotals({ ...base, exact: 1.24 })), '$1.24', 'вся сумма настоящая — без «≈»');
assert.equal(costChipText(costTotals({ ...base, exact: 1.24, unpriced: 1 })), '≈ $1.24', 'есть ходы без цены — неточно');
assert.equal(costChipText(costTotals({ ...base, spent: 0, turns: 0 })), '$0');
assert.equal(costChipText(costTotals({ ...base, spent: 0, turns: 0 }), { noDataHint: true }), '$0 · нет данных');
assert.equal(costChipText(costTotals({ ...base, spent: 0, turns: 2, unpriced: 2 })), '≈ $0');
// Чаты задачи доски — в сумму чипа.
const withChats = costTotals({ ...base, chatSpent: 0.76, chatTurns: 3, chatUnpriced: 1 });
assert.deepEqual([withChats.spent, withChats.turns, withChats.unpriced], [2, 10, 1]);

// Подсказка.
const tip = costTooltip(costTotals({ ...base, exact: 0.5, unpriced: 2 }));
assert.match(tip, /7 ходов модели/);
assert.match(tip, /точно \$0\.50 \+ оценка/);
assert.match(tip, /2 хода без цены/);
assert.match(costTooltip(costTotals({ ...base, exact: 1.24 })), /точно: настоящая/);
assert.match(costTooltip(costTotals({ ...base, spent: 0, turns: 0 })), /пока нет/);

// Разбивка: по убыванию, свёртка после пяти строк (шесть — показываем все).
const row = (phase: string, cost: number, turns = 1, label = ''): CostRow => ({ phase, label, model: 'opus', turns, cost, exact: 0, unpriced: 0 });
const rows = [row('review', 0.1), row('running', 1), row('planning', 0.5), row('rework', 0.4, 3), row('gate', 0.4, 1), row('chat', 0.2, 1, 'Сделать с Claude'), row('subagent', 0.05)];
const c = costRows(rows, false);
assert.deepEqual(
  c.shown.map((r) => r.phase),
  ['running', 'planning', 'rework', 'gate', 'chat'],
);
assert.equal(c.hidden, 2);
assert.equal(costRows(rows, true).shown.length, 7);
assert.equal(costRows(rows.slice(0, 6), false).hidden, 0);

// Подписи.
assert.equal(rowLabel(row('rework', 0)), 'Доработка');
assert.equal(rowLabel(row('chat', 0, 1, 'Сделать с Claude')), 'Чат «Сделать с Claude»');
assert.equal(rowLabel(row('running', 0, 1, 'доска #12')), 'Работа · доска #12');
assert.equal(rowLabel(row('weird', 0)), 'weird');

console.log('taskCost: ok');
