import assert from 'node:assert/strict';
import { HEAD_HIDE_PX, HEAD_SHOWN, headStep, type HeadState } from './chatHead.ts';

const run = (steps: { d: number; dist: number; room?: number; byUser?: boolean }[], s: HeadState = HEAD_SHOWN) =>
  steps.reduce((st, e) => headStep(st, { room: 5000, byUser: true, ...e }), s);

// Листает назад (вверх, к старому) — прячется после порога.
let s = run([{ d: -10, dist: 10 }, { d: -10, dist: 20 }]);
assert.equal(s.hidden, false);
s = run([{ d: -10, dist: 30 }, { d: -10, dist: 40 }, { d: -10, dist: 50 }], s);
assert.equal(s.hidden, true);

// Листает вперёд (вниз) посреди истории — тоже прячется; не у низа — не возвращается.
s = run([{ d: 15, dist: 900 }, { d: 15, dist: 885 }, { d: 15, dist: 870 }]);
assert.equal(s.hidden, true);
s = run([{ d: 200, dist: 600 }, { d: 300, dist: 300 }, { d: 290, dist: 10 }], s);
assert.equal(s.hidden, true);

// Дрожь пальца туда-сюда тоже прокрутка человека: копится по модулю.
assert.equal(run(Array.from({ length: 8 }, (_, i) => ({ d: i % 2 ? 6 : -6, dist: 500 }))).hidden, true);

// До низа ≤ 2 px — возвращается; 3 px — ещё нет.
assert.equal(run([{ d: 7, dist: 3 }], { hidden: true, acc: 99 }).hidden, true);
assert.deepEqual(run([{ d: 1, dist: 2 }], { hidden: true, acc: 99 }), HEAD_SHOWN);
// Отскок iOS за низом (dist < 0) — тоже низ.
assert.deepEqual(run([{ d: 5, dist: -12 }], { hidden: true, acc: 99 }), HEAD_SHOWN);
// Возврат обнуляет накопленное: после него снова нужен полный порог.
s = run([{ d: -(HEAD_HIDE_PX - 1), dist: HEAD_HIDE_PX + 1 }]);
assert.equal(s.hidden, false);

// Прокрутка самой лентой (держание низа, якорь, отступ под шапку) не прячет, но у низа возвращает.
assert.equal(run([{ d: -500, dist: 500, byUser: false }]).hidden, false);
assert.deepEqual(run([{ d: 500, dist: 0, byUser: false }], { hidden: true, acc: 50 }), HEAD_SHOWN);
assert.equal(run([{ d: 500, dist: 400, byUser: false }], { hidden: true, acc: 50 }).hidden, true);

// Лента короче экрана — прокручивать нечего, шапка на месте.
assert.deepEqual(run([{ d: -100, dist: 50, room: 0 }], { hidden: true, acc: 50 }), HEAD_SHOWN);

// Без изменений — тот же объект (вызывающий не трогает DOM зря).
assert.equal(headStep(HEAD_SHOWN, { d: 0, dist: 0, room: 100, byUser: false }), HEAD_SHOWN);

console.log('chatHead: ok');
