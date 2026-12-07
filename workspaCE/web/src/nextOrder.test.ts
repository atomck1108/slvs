import assert from 'node:assert/strict';
import { REORDER_MS, applyOrder, byLastAgent, nextOrder } from './nextOrder.ts';

const t = (id: number, lastAgentAt?: string) => ({ id, lastAgentAt });
const list = [t(1), t(2, '2026-11-20T10:00:00Z'), t(3, '2026-11-20T12:00:00Z'), t(4)];
// Свежая работа агента — выше; без чатов — в прежнем порядке после.
assert.deepEqual(byLastAgent(list), [3, 2, 1, 4]);
const first = nextOrder(list, null, 1000);
assert.deepEqual(first.ids, [3, 2, 1, 4]);
// Агент поработал в задаче 1, но порядок не прыгает раньше REORDER_MS.
const busy = [t(1, '2026-11-20T13:00:00Z'), t(2, '2026-11-20T10:00:00Z'), t(3, '2026-11-20T12:00:00Z'), t(4)];
assert.equal(nextOrder(busy, first, 1000 + REORDER_MS - 1), first);
// Новая задача — в конец, без пересортировки остальных.
const withNew = nextOrder([...busy, t(5, '2026-11-20T14:00:00Z')], first, 2000);
assert.deepEqual(withNew.ids, [3, 2, 1, 4, 5]);
assert.equal(withNew.at, first.at);
// Ушедшая задача исчезает.
assert.deepEqual(nextOrder(busy.filter((x) => x.id !== 2), first, 2000).ids, [3, 1, 4]);
// Прошло REORDER_MS (или заход на страницу — prev = null) — пересчёт.
assert.deepEqual(nextOrder(busy, first, 1000 + REORDER_MS).ids, [1, 3, 2, 4]);
assert.deepEqual(applyOrder(busy, first).map((x) => x.id), [3, 2, 1, 4]);
console.log('nextOrder: ok');
