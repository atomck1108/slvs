import assert from 'node:assert/strict';
import type { AgtxTask } from '../../shared/types.ts';
import { taskLinks } from './mdLinks.ts';
import { workCounts } from './workCounts.ts';
import type { WorkTask } from '../../shared/types.ts';
import { DEFAULT_COLUMN_SETTINGS, columnDropAction, effectiveFrozen, columnNeighbours, layoutColumns, reconcileFrozen } from './boardColumns.ts';

const t = (id: string, status: AgtxTask['status'], extra: Partial<AgtxTask> = {}) => ({ id, status, priority: 'normal', ...extra }) as AgtxTask;
const tasks = [t('a', 'backlog'), t('b', 'running'), t('c', 'review'), t('d', 'done')];

// По умолчанию пустая Planning прячется, Review с задачей видна.
let l = layoutColumns(tasks, DEFAULT_COLUMN_SETTINGS, new Set());
assert.deepEqual(l.visible.map((v) => v.col.key), ['backlog', 'running', 'review', 'done']);
assert.deepEqual(l.hidden, [{ col: l.hidden[0].col, count: 0, manual: false }]);
assert.equal(l.hidden[0].col.key, 'planning');
// Показанная вручную пустая — видна; скрытая вручную — в «скрытых» со счётом.
l = layoutColumns(tasks, { ...DEFAULT_COLUMN_SETTINGS, hiddenColumns: ['review'] }, new Set(['planning']));
assert.deepEqual(l.visible.map((v) => v.col.key), ['backlog', 'planning', 'running', 'done']);
assert.deepEqual(l.hidden.map((h) => [h.col.key, h.count, h.manual]), [['review', 1, true]]);
// Автоскрытие выключено — все пять.
assert.equal(layoutColumns([], { ...DEFAULT_COLUMN_SETTINGS, autoHideEmpty: false }, new Set()).visible.length, 5);
// Этапы отметками: одна колонка «В работе».
l = layoutColumns(tasks, { ...DEFAULT_COLUMN_SETTINGS, mergePhases: true }, new Set());
assert.deepEqual(l.visible.map((v) => [v.col.key, v.items.length]), [['backlog', 1], ['active', 2], ['done', 1]]);

// ↑/↓ внутри группы (живые отдельно от стоящих).
const col = [t('x', 'backlog', { priority: 'high' }), t('y', 'backlog'), t('z', 'backlog'), t('f', 'backlog', { dormant: 'заморожена' })];
const nb = columnNeighbours(col);
assert.deepEqual(nb.get('y')?.up, { level: 'high', before: 'x' });
assert.equal(nb.get('x')?.up, null);
assert.deepEqual(nb.get('x')?.down, { level: 'normal', before: 'z' });
assert.deepEqual(nb.get('y')?.down, { level: 'normal', before: null });
assert.equal(nb.get('z')?.down, null, 'стоящая ниже — не сосед');
assert.equal(nb.get('f')?.up, null, 'стоящая — своя группа');
console.log('boardColumns: ok');

// Бросок на колонку: только вперёд по допустимому переходу.
{
  assert.equal(columnDropAction('backlog', 'planning', 'merge'), 'move_to_planning');
  assert.equal(columnDropAction('planning', 'running', 'merge'), 'move_to_running');
  assert.equal(columnDropAction('running', 'review', 'merge'), 'move_to_review');
  assert.equal(columnDropAction('review', 'done', 'merge'), 'move_to_done_and_merge');
  assert.equal(columnDropAction('review', 'done', 'ask'), 'move_to_done');
  assert.equal(columnDropAction('running', 'backlog', 'merge'), null);
  assert.equal(columnDropAction('done', 'review', 'merge'), null);
  assert.equal(columnDropAction('backlog', 'done', 'merge'), null);
  // «Заморозить» → «Разморозить» сразу после нажатия, до ответа сервера.
  const card = t('f', 'backlog', { frozen: false });
  let pending: Record<string, boolean> = { f: true };
  assert.equal(effectiveFrozen(card, pending), true);
  // Доска ещё старая — ожидание держится; пришла новая — снимается.
  assert.equal(reconcileFrozen(pending, [card]), pending);
  pending = reconcileFrozen(pending, [t('f', 'backlog', { frozen: true })]);
  assert.deepEqual(pending, {});
  assert.equal(effectiveFrozen(t('f', 'backlog', { frozen: true }), pending), true);
  assert.equal(effectiveFrozen(t('g', 'backlog'), {}), false);
}

// «#12» в чате — ссылка на задачу доски; Redmine (5 цифр), цвета, код и готовые ссылки не трогаются.
assert.equal(taskLinks('см. #12 и (#3)', 'mega'), 'см. [#12](#/p/mega/board?task=12) и ([#3](#/p/mega/board?task=3))');
assert.equal(taskLinks('#12346 · #fff · `#12` · [#7](x)', 'mega'), '#12346 · #fff · `#12` · [#7](x)');
assert.equal(taskLinks('#5', undefined), '#5');

// Счётчики страницы задач: в работе — этапы доски без замороженных, новых — Backlog, заметки отдельно.
{
  const w = (key: string, stage: string, extra: Record<string, unknown> = {}) => ({ key, stage, source: 'board', readiness: { next: null }, ...extra }) as unknown as WorkTask;
  const c = workCounts([
    w('a', 'dev', { board: { number: 1, frozen: false, percent: 25, approximate: true } }),
    w('b', 'dev', { board: { number: 2, frozen: true, percent: 25, approximate: true } }),
    w('c', 'new', { board: { number: 3, frozen: false, percent: 0, approximate: true } }),
    w('x', 'dev', { board: { number: 4, frozen: false, percent: 40, approximate: false, phase: 'blocked' } }),
    w('n', 'dev', { source: 'note' }),
    w('d', 'done'),
    w('z', 'done', { board: { number: 5, frozen: false, percent: 100, approximate: false, phase: 'blocked' } }),
  ]);
  assert.deepEqual([c.active.map((t) => t.key), c.fresh.map((t) => t.key), c.notes], [['a'], ['c'], 1]);
  assert.deepEqual(c.blocked.map((t) => t.key), ['x'], 'ждёт тебя — по фазе своей доски, без agtx');
}
