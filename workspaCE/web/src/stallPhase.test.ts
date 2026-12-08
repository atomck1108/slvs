// Полоса зависания: «нет ответа модели» — только когда модель правда молчит, а не работает
// инструментами (`stallPhase.ts`, `SessionDiag.tsx`).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { runningTool, TOOL_ACTIVE, workPhase } from './components/stallPhase.ts';
import { SILENT_AFTER, STALL_AFTER, TOOLS_QUIET, TOOLS_STALL } from './components/SessionDiag.tsx';

const now = Date.parse('2026-12-08T10:00:00Z');
const at = (msAgo: number) => new Date(now - msAgo).toISOString();

const tool = (status: 'running' | 'ok', ts: string, extra: object = {}) => ({ kind: 'tool' as const, id: `${status}${ts}`, ts, name: 'Bash', input: {}, status, result: null, parentId: null, ...extra });
const asst = (ts: string) => ({ kind: 'assistant' as const, id: 'a', ts, text: 'ок', streaming: false, parentId: null });
const user = (ts: string) => ({ kind: 'user' as const, id: 'u', ts, text: 'давай', withContext: false });

// --- что выполняется: свежий running-инструмент, фон и старые записи не в счёт ---
{
  assert.equal(runningTool([asst(at(5000)), tool('running', at(3000))], now), 'Bash');
  assert.equal(runningTool([tool('running', at(3000)), asst(at(1000))], now), 'Bash', 'за текстом тоже идёт');
  assert.equal(runningTool([tool('ok', at(3000)), asst(at(1000))], now), null);
  assert.equal(runningTool([tool('running', at(TOOL_ACTIVE + 1000))], now), null, 'просроченный от прерванного хода — не работа');
  assert.equal(runningTool([tool('running', at(3000), { subagent: { background: true } })], now), null, 'фоновый ответа не ждёт');
  assert.equal(runningTool([tool('running', at(3000)), user(at(1000))], now), 'Bash', 'сообщение владельца посреди хода не обрывает поиск');
}

// --- фаза хода: до первого события ждёт, после инструментов — работает, после текста — пишет ---
{
  assert.equal(workPhase([], undefined), 'wait');
  assert.equal(workPhase([user(at(9000))], undefined), 'wait', 'своё сообщение — не событие модели');
  assert.equal(workPhase([tool('ok', at(5000))], at(5000)), 'tools');
  assert.equal(workPhase([tool('ok', at(5000)), tool('running', at(3000))], at(5000)), 'tools');
  assert.equal(workPhase([tool('ok', at(5000)), asst(at(1000))], at(5000)), 'text');
  assert.equal(workPhase([], at(2000)), 'tools', 'событие было, стрим ещё не дошёл до ленты');
}

// --- пороги: между инструментами молчание терпим дольше, но не бесконечно ---
{
  assert.ok(TOOLS_QUIET > SILENT_AFTER && TOOLS_STALL > STALL_AFTER, 'отсрочка, а не отмена');
}

// --- полоса: «нет ответа модели» рисуется только на настоящей тишине ---
{
  const src = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'components/SessionDiag.tsx'), 'utf8');
  assert.ok(src.includes("const tools = phase === 'tools';"), 'фаза хода учитывается');
  assert.ok(src.includes('silent >= (tools ? TOOLS_QUIET : SILENT_AFTER) && !tool'), 'тишина после инструментов — со своим сроком');
  assert.ok(src.includes('silent >= (tools ? TOOLS_STALL : STALL_AFTER)'), 'зависание между инструментами — тоже отсрочено');
  assert.ok(src.includes('думает над результатом инструмента'), 'вместо «нет ответа» — что на самом деле происходит');
  assert.ok(!/silent >= SILENT_AFTER\) line = /.test(src), 'старая строка «нет ответа» без проверки фазы не вернётся');
}

console.log('stall phase: ok');
