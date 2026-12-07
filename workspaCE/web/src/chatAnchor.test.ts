import assert from 'node:assert/strict';
import { anchorShift } from './chatAnchor.ts';

// Сверху вставили 5000 px, человек не двигал ленту: якорь уехал вниз на 5000 — прокрутить на 5000.
assert.equal(anchorShift({ marks: [{ top: 120, now: 5120 }], scrollTop: 40, scrollHeight: 9000 }, 40, 14000), 5000);

// Между замером и дорисовкой палец прокрутил ещё 30 px назад (scrollTop 40 → 10, якорь +30 на экране):
// поправка — только вставка, прокрутка человека сохраняется.
assert.equal(anchorShift({ marks: [{ top: 120, now: 5150 }], scrollTop: 40, scrollHeight: 9000 }, 10, 14000), 5000);

// Первое сообщение пересоздано (группа слилась с дорисованным) — по следующему уцелевшему.
assert.equal(
  anchorShift({ marks: [{ top: 100, now: null }, { top: 300, now: 3300 }], scrollTop: 0, scrollHeight: 4000 }, 0, 7000),
  3000,
);

// Ни одного уцелевшего — по приросту высоты ленты.
assert.equal(anchorShift({ marks: [{ top: 100, now: null }], scrollTop: 0, scrollHeight: 4000 }, 0, 6500), 2500);

console.log('chatAnchor ok');
