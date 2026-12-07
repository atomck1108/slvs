import assert from 'node:assert/strict';
import { getShared } from './api.ts';

let calls = 0;
let release: (r: Response) => void = () => {};
globalThis.fetch = (() => {
  calls++;
  return new Promise<Response>((resolve) => {
    release = resolve;
  });
}) as typeof fetch;

// Два одинаковых запроса, пока первый в пути, — один fetch, общий ответ.
const a = getShared<{ n: number }>('/api/tasks');
const b = getShared<{ n: number }>('/api/tasks');
assert.equal(calls, 1);
release(new Response('{"n":1}', { status: 200 }));
const [ra, rb] = await Promise.all([a, b]);
assert.deepEqual(ra.data, { n: 1 });
assert.equal(ra.raw, '{"n":1}');
assert.equal(rb, ra);

// Ответ пришёл — следующий запрос идёт на сервер заново; другой url — свой запрос.
const c = getShared('/api/tasks');
const d = getShared('/api/claude/stop');
assert.equal(calls, 3);
release(new Response('{}', { status: 200 }));
await d;

// Ошибка достаётся всем ждущим, после неё запрос снова идёт на сервер.
const e1 = getShared('/api/x');
const e2 = getShared('/api/x');
assert.equal(calls, 4);
release(new Response('{"error":"нет"}', { status: 500 }));
await assert.rejects(e1, /нет/);
await assert.rejects(e2, /нет/);
void getShared('/api/x');
assert.equal(calls, 5);
void c;

console.log('api: ok');
