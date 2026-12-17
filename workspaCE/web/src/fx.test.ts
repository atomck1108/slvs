import assert from 'node:assert/strict';
import { appendedAfterKnown, FX_KEYFRAMES, placeChanges } from './fx.ts';

// Новые в ленте — только дописанные после последнего известного: не первая отрисовка и не догрузка сверху.
const known = (k: Set<string>) => (x: string) => k.has(x);
assert.deepEqual(appendedAfterKnown(['a', 'b'], known(new Set())), []);
assert.deepEqual(appendedAfterKnown(['a', 'b', 'c'], known(new Set(['a', 'b']))), ['c']);
assert.deepEqual(appendedAfterKnown(['old', 'a', 'b'], known(new Set(['a', 'b']))), []);
assert.deepEqual(appendedAfterKnown(['old', 'a', 'b', 'new'], known(new Set(['a', 'b']))), ['new']);

// Доска: первая раскладка — ничего; новая карточка и переезд — по отдельности.
const m = (o: Record<string, string>) => new Map(Object.entries(o));
assert.deepEqual(placeChanges(null, m({ x: 'todo:0' })), { fresh: [], moved: [] });
// x ушла в другую колонку — переезд; y, w, v сдвинулись вверх за ней — не переезд (иначе едет вся колонка).
assert.deepEqual(
  placeChanges(m({ x: 'todo:0', y: 'todo:1', w: 'todo:2', v: 'todo:3' }), m({ x: 'running:0', y: 'todo:0', w: 'todo:1', v: 'todo:2', z: 'todo:3' })),
  { fresh: ['z'], moved: ['x'] },
);
// Обмен местами (↑/↓) — обе карточки едут.
assert.deepEqual(placeChanges(m({ x: 'todo:0', y: 'todo:1', w: 'todo:2' }), m({ y: 'todo:0', x: 'todo:1', w: 'todo:2' })), { fresh: [], moved: ['y', 'x'] });

// Кадры Web Animations — только композитинг (как @keyframes в cssPerf.test.ts).
for (const [name, frames] of Object.entries(FX_KEYFRAMES))
  for (const f of frames)
    for (const prop of Object.keys(f)) assert.ok(['opacity', 'transform', 'offset'].includes(prop), `${name}: ${prop}`);

console.log('fx ok');
