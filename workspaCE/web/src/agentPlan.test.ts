import assert from 'node:assert/strict';
import {
  addStep,
  chatPlanKey,
  contextLabel,
  memoryQuery,
  isActive,
  moveStep,
  openByDefault,
  planRows,
  setStatus,
  type AgentMemoryView,
  type PlanStep,
} from './agentPlan.ts';

const steps: PlanStep[] = [
  { id: 1, text: 'Починить зависание доски на сортировке', status: 'doing' },
  { id: 2, text: 'Довести PR #350 до слияния', status: 'todo' },
  { id: 3, text: 'Разобрать жалобу на ветки релиза', status: 'waiting', question: 'Какую ветку брать?' },
];

// Перестановка владельцем.
assert.deepEqual(moveStep(steps, 2, 0).map((s) => s.id), [3, 1, 2]);
assert.equal(moveStep(steps, 1, 1), steps);
assert.equal(moveStep(steps, 0, 9), steps);
// Один «сейчас».
const cur = setStatus(steps, 2, 'doing');
assert.deepEqual(cur.map((s) => s.status), ['todo', 'doing', 'waiting']);
assert.equal(setStatus(steps, 1, 'done')[0].status, 'done');
// Новый пункт: без текущего — сразу «сейчас».
assert.equal(addStep([], 'Свести журналы панели в отчёт')[0].status, 'doing');
assert.equal(addStep(steps, '  ').length, 3);
assert.equal(addStep(steps, 'Новое направление работы').at(-1)?.status, 'todo');
assert.ok(isActive(steps[2]) && !isActive({ ...steps[0], status: 'done' }));
// Шапка.
assert.equal(contextLabel({ tokens: null, window: 200000, percent: null, compactAt: 50, compactions: 0 }), null);

console.log('agentPlan: ok');

// План агента задачи развёрнут сам, пока активных пунктов меньше пяти (и они есть).
const viewOf = (st: PlanStep[]) => ({ plan: { goal: '', steps: st, nextId: 9 } }) as unknown as AgentMemoryView;
assert.equal(openByDefault(viewOf(steps)), true);
assert.equal(openByDefault(viewOf([])), false);
assert.equal(openByDefault(null), false);
const five = [1, 2, 3, 4, 5].map((id): PlanStep => ({ id, text: `Направление работы номер ${id}`, status: 'todo' }));
assert.equal(openByDefault(viewOf(five)), false);
assert.equal(openByDefault(viewOf([...five.slice(0, 4), { ...five[4], status: 'done' }])), true);
// Чтение плана: сделанные из архива и плана, активные по порядку, снятые не видны.
const rows = planRows({
  goal: '',
  nextId: 6,
  archive: [{ id: 1, text: 'Старое направление сделано', status: 'done' }],
  steps: [...steps, { id: 4, text: 'Готово, но ещё не убрано', status: 'done' }, { id: 5, text: 'Снятое направление работы', status: 'dropped' }],
});
assert.deepEqual(rows.done.map((s) => s.id), [1, 4]);
assert.deepEqual(rows.active.map((s) => s.id), [1, 2, 3]);
assert.deepEqual(planRows(null), { done: [], active: [] });

// План обычного чата: ключ задачи панели → ключ плана; маршрут — `?chat=`.
assert.equal(chatPlanKey(null, false), 'general');
assert.equal(chatPlanKey(null, true), null);
assert.equal(chatPlanKey('12346', false), '12346');
assert.equal(chatPlanKey('board:abc', false), null);
assert.equal(memoryQuery('t 1', 'x'), '?task=t%201');
assert.equal(memoryQuery(null, 'issue:12'), '?chat=issue%3A12');
assert.equal(memoryQuery(null, null), '');
