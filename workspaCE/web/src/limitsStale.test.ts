import assert from 'node:assert/strict';
import { hasWindowData, windowView, worstUtilization } from './limitsStale.ts';

const now = Date.parse('2026-11-25T08:00:00Z');

// Окно ещё идёт — текущая загрузка.
assert.deepEqual(windowView({ utilization: 0.95, resetAt: '2026-11-25T09:00:00Z' }, now), { pct: 95, was: null });
// Сброс прошёл — цифра устарела, показываем «было».
assert.deepEqual(windowView({ utilization: 0.95, resetAt: '2026-11-25T07:00:00Z' }, now), { pct: null, was: 95 });
// Нет времени сброса — цифра как есть.
assert.deepEqual(windowView({ utilization: 0.4, resetAt: null }, now), { pct: 40, was: null });
// Нет данных.
assert.deepEqual(windowView({ utilization: null, resetAt: '2026-11-25T09:00:00Z' }, now), { pct: null, was: null });

// Сбросившееся окно не делает учётку «красной».
assert.equal(worstUtilization([{ utilization: 0.95, resetAt: '2026-11-25T07:00:00Z' }, { utilization: 0.3, resetAt: null }], now), 0.3);
assert.equal(worstUtilization([], now), 0);

assert.equal(hasWindowData([{ utilization: null, resetAt: null }]), false);
assert.equal(hasWindowData([{ utilization: 0, resetAt: null }]), true);

console.log('limitsStale ok');
