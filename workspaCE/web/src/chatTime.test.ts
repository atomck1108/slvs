import assert from 'node:assert/strict';
import type { ChatItem } from '../../shared/types.ts';
import { toolsTiming, withDaySeparators } from './chatTime.ts';
import { dayKey, dayLabel, formatDuration, formatFullTime, formatTime } from './format.ts';
import { groupChat, type ToolItem } from './toolBrief.ts';

// Метки строим местным конструктором Date: проверка верна в любом поясе машины.
const at = (y: number, mo: number, d: number, h: number, mi: number, s = 0) => new Date(y, mo - 1, d, h, mi, s).toISOString();
const now = new Date(2026, 10, 13, 15, 0); // 13 ноября 2026, 15:00 местного

// Сегодня — только время, вчера — «вчера», раньше — дата, другой год — с годом.
assert.equal(formatTime(at(2026, 11, 13, 14, 5), now), '14:05');
assert.equal(formatTime(at(2026, 11, 13, 0, 1), now), '00:01');
assert.equal(formatTime(at(2026, 11, 12, 23, 59), now), 'вчера 23:59');
assert.equal(formatTime(at(2026, 11, 11, 9, 30), now), '11 нояб. 09:30');
assert.match(formatTime(at(2025, 11, 12, 9, 30), now), /^12 нояб\. 2025( г\.)? 09:30$/);
// Сутки через границу месяца и года.
assert.equal(formatTime(at(2026, 12, 31, 22, 0), new Date(2027, 0, 1, 1, 0)), 'вчера 22:00');
// Нет времени или мусор — пусто.
assert.equal(formatTime('', now), '');
assert.equal(formatTime('не время', now), '');

// Подсказка — с секундами.
assert.match(formatFullTime(at(2026, 11, 13, 14, 5, 7)), /13 ноября 2026.*14:05:07/);

// Подписи дней и местный ключ дня (полночь по местному, а не по UTC).
assert.equal(dayLabel(at(2026, 11, 13, 0, 0), now), 'Сегодня');
assert.equal(dayLabel(at(2026, 11, 12, 23, 59), now), 'Вчера');
assert.equal(dayLabel(at(2026, 11, 11, 12, 0), now), '11 ноября');
assert.match(dayLabel(at(2025, 11, 11, 12, 0), now), /^11 ноября 2025/);
assert.equal(dayKey(at(2026, 11, 13, 0, 5)), '2026-11-13');
assert.equal(dayKey(at(2026, 11, 12, 23, 55)), '2026-11-12');

assert.equal(formatDuration(133_000), '2 мин 13 с');
assert.equal(formatDuration(3_725_000), '1 ч 2 мин');

// Разделители дней: перед первым пунктом каждого дня, пункты без времени их не ставят.
const user = (id: string, ts: string): ChatItem => ({ kind: 'user', id, ts, text: id, withContext: false });
const tool = (id: string, ts: string, endTs?: string, status: ToolItem['status'] = 'ok'): ToolItem => ({
  kind: 'tool',
  id,
  ts,
  name: 'Bash',
  input: { command: 'ls' },
  status,
  result: status === 'running' ? null : '',
  parentId: null,
  ...(endTs ? { endTs } : {}),
});
const items: ChatItem[] = [
  user('a', at(2026, 11, 11, 10, 0)),
  user('b', at(2026, 11, 11, 18, 0)),
  tool('t1', at(2026, 11, 12, 23, 58), at(2026, 11, 13, 0, 1)),
  user('c', at(2026, 11, 13, 0, 2)),
  user('d', ''),
  user('e', at(2026, 11, 13, 9, 0)),
];
const rows = withDaySeparators(groupChat(items, false), now);
const shape = rows.map((r) => (r.kind === 'day' ? `[${r.label}]` : r.kind === 'tools' ? 'tools' : r.kind === 'subagent' ? r.id : r.item.id));
assert.deepEqual(shape, ['[11 ноября]', 'a', 'b', '[Вчера]', 'tools', '[Сегодня]', 'c', 'd', 'e']);
assert.equal(new Set(rows.map((r) => (r.kind === 'day' ? r.id : ''))).size, 4, 'ключи разделителей различны');
// Работает и на голых ChatItem (просмотр чата в «Чатах проекта»).
assert.deepEqual(
  withDaySeparators(items, now).filter((r) => r.kind === 'day').map((r) => (r.kind === 'day' ? r.label : '')),
  ['11 ноября', 'Вчера', 'Сегодня'],
);

// Группа инструментов: начало — первый вызов, длительность — до последнего результата.
const t0 = at(2026, 11, 13, 14, 5, 0);
assert.deepEqual(toolsTiming([tool('x', t0, at(2026, 11, 13, 14, 6, 0)), tool('y', at(2026, 11, 13, 14, 5, 30), at(2026, 11, 13, 14, 7, 13))]), {
  start: t0,
  durationMs: 133_000,
});
// Идёт или старая запись без конца — только начало.
assert.deepEqual(toolsTiming([tool('x', t0, undefined, 'running')]), { start: t0, durationMs: null });
assert.deepEqual(toolsTiming([tool('x', t0)]), { start: t0, durationMs: null });

console.log('chatTime: ok');
