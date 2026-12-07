// Живые фразы на касания: запрос к модели с ограничением частоты, локальная фраза при выключенных
// живых репликах, таймауте и ошибке; ответ, перебитый новым касанием, не говорится.
import assert from 'node:assert/strict';

import { TOUCH_RECENT, TouchLive, type TouchAsk, type TouchLine } from './companion/touchLive.ts';

const ask: TouchAsk = { zone: 'head', gesture: 'stroke', kind: 'pleasant', emotion: 'relaxed' };
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

// Выключено — ни одного запроса, сразу локальная фраза.
{
  let calls = 0;
  const t = new TouchLive(async () => {
    calls += 1;
    return { text: 'x' };
  });
  assert.equal(t.ask(ask, 0), null);
  assert.equal(calls, 0);
}

// Включено: фраза модели и что ушло в запрос; частые касания — без запроса.
{
  const seen: TouchAsk[] = [];
  const t = new TouchLive(async (a) => {
    seen.push(a);
    return { text: 'Мрр, ещё!', emotion: 'relaxed', model: 'glm-4.5-air' } as TouchLine;
  }, 2500, 1000);
  t.enabled = true;
  const p = t.ask(ask, 10_000);
  assert.ok(p);
  assert.deepEqual(await p, { line: { text: 'Мрр, ещё!', emotion: 'relaxed', model: 'glm-4.5-air' } });
  assert.deepEqual(seen, [ask]);
  assert.equal(t.ask(ask, 12_400), null, 'через 2,4 с — локальная фраза, без запроса');
  const again = t.ask(ask, 12_500);
  assert.ok(again, 'через 2,5 с — снова модель');
  await again;
  assert.equal(seen.length, 2);
}

// Таймаут и ошибка — локальная фраза; пока запрос идёт, второго нет.
{
  let calls = 0;
  const t = new TouchLive(() => {
    calls += 1;
    return new Promise<TouchLine>(() => undefined);
  }, 0, 30);
  t.enabled = true;
  const p = t.ask(ask, 0);
  assert.ok(p);
  assert.equal(t.ask(ask, 1), null, 'запрос идёт — второго не шлём');
  // Новое касание перебило ожидание: фраза прошлого не говорится (новое уже сказало локальную).
  assert.equal(await p, 'stale');
  const q = t.ask(ask, 100);
  assert.ok(q, 'после таймаута можно снова');
  assert.equal(await q, 'local', 'модель не успела — локальная фраза');
  assert.equal(calls, 2);

  const bad = new TouchLive(async () => {
    throw new Error('503');
  }, 0, 1000);
  bad.enabled = true;
  assert.equal(await bad.ask(ask, 0), 'local', 'ошибка сервера — локальная фраза');
  const empty = new TouchLive(async () => ({ text: '  ' }), 0, 1000);
  empty.enabled = true;
  assert.equal(await empty.ask(ask, 0), 'local', 'пустая фраза — локальная');
}

// Поздний ответ после таймаута не говорится второй раз.
{
  let release: (l: TouchLine) => void = () => undefined;
  const t = new TouchLive(() => new Promise<TouchLine>((r) => (release = r)), 0, 20);
  t.enabled = true;
  const results: unknown[] = [];
  const p = t.ask(ask, 0)!.then((r) => results.push(r));
  await sleep(40);
  release({ text: 'поздно' });
  await p;
  await sleep(5);
  assert.deepEqual(results, ['local']);
}

// Сохранённые живые фразы: звучат вместо заготовок, недавние не повторяются, места не смешиваются.
{
  const t = new TouchLive(async () => ({ text: 'x' }));
  let i = 0;
  const seq = () => ((i++ * 0.37) % 1);
  // Без сохранённых — заготовка.
  assert.equal(t.pick('head.tap', true, 'заготовка', seq), 'заготовка');
  const saved = Array.from({ length: 9 }, (_, n) => ({ key: 'head.tap', warm: true, text: `живая ${n}` }));
  t.load([...saved, { key: 'head.tap', warm: false, text: 'холодная' }, { key: 'face.tap', warm: true, text: 'щека' }]);
  const said: string[] = [];
  for (let n = 0; n < 40; n += 1) said.push(t.pick('head.tap', true, 'заготовка', seq));
  const pool = new Set([...saved.map((l) => l.text), 'заготовка']);
  assert.ok(said.every((x) => pool.has(x)), 'только фразы этого места и симпатии');
  assert.ok(new Set(said).size >= 8, `фразы разные: ${new Set(said).size}`);
  for (let n = 1; n < said.length; n += 1) {
    const back = said.slice(Math.max(0, n - TOUCH_RECENT), n);
    assert.ok(!back.includes(said[n]), `«${said[n]}» повторилась раньше ${TOUCH_RECENT} фраз`);
  }
  // Два варианта — чередуются.
  const two = new TouchLive(async () => ({ text: 'x' }));
  two.load([{ key: 'enough', warm: false, text: 'хватит' }]);
  const alt = [0, 1, 2, 3].map(() => two.pick('enough', false, 'ну всё', () => 0));
  assert.deepEqual(alt, ['хватит', 'ну всё', 'хватит', 'ну всё']);
  // Только что сказанная живая фраза — в запасе и не звучит следующей.
  const live = new TouchLive(async () => ({ text: 'x' }));
  live.remember('arm.tap', true, 'свежая');
  live.said('arm.tap', true, 'свежая');
  assert.equal(live.pick('arm.tap', true, 'заготовка', () => 0), 'заготовка');
  assert.equal(live.pick('arm.tap', true, 'заготовка', () => 0), 'свежая');
}

console.log('companionTouchLive: ok');
