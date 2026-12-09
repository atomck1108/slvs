// Лента сессии без React: редьюсер событий стрима, снимок поверх кэша, кэш лент. `yarn test`.
import assert from 'node:assert/strict';
import type { ChatItem, SessionState } from '../../../../shared/types.ts';
import { EMPTY_VIEW, LIVE_KEEP, LIVE_MAX, SNAPSHOT_KEEP, cacheTail, cacheView, mergeSnapshot, reduce, viewCache, type View } from './sessionView.ts';

const state = (status: SessionState['status'] = 'idle'): SessionState =>
  ({ id: 's1', sdkSessionId: 'sdk1', projectId: 'p', taskKey: null, coordinator: false, title: 't', status, permissionMode: null, model: null, cwd: '/', costUsd: 0, createdAt: '', mcp: [], error: null }) as SessionState;
const user = (id: string, ts = id): ChatItem => ({ kind: 'user', id, ts, text: id, withContext: false });
const asst = (id: string, text = '', ts = id): ChatItem => ({ kind: 'assistant', id, ts, text, streaming: true, parentId: null });
const view = (items: ChatItem[], older = 0): View => ({ sid: 's1', state: state(), items, gone: false, older });

// Снимок на пустую ленту — как есть; sid остаётся.
{
  const v = reduce({ ...EMPTY_VIEW, sid: 's1' }, { type: 'snapshot', state: state(), items: [user('a')], older: 3 });
  assert.equal(v.sid, 's1');
  assert.equal(v.older, 3);
  assert.deepEqual(v.items.map((i) => i.id), ['a']);
}

// Снимок поверх кэша: совпавшие элементы — те же объекты (memo не перерисует), изменённые — новые.
{
  const a = user('a');
  const b = asst('b', 'old');
  const v = mergeSnapshot(view([a, b]), state('running'), [user('a'), asst('b', 'new')], 0);
  assert.equal(v.items[0], a, 'совпавший элемент — прежний объект');
  assert.notEqual(v.items[1], b);
  assert.equal((v.items[1] as { text: string }).text, 'new');
  assert.equal(v.state?.status, 'running');
}

// Догруженное раньше старое остаётся над хвостом снимка, older — прежний.
{
  const v = mergeSnapshot(view([user('0'), user('1'), user('2')], 5), state(), [user('1'), user('2'), user('3')], 7);
  assert.deepEqual(v.items.map((i) => i.id), ['0', '1', '2', '3']);
  assert.equal(v.older, 5);
}

// Дельта дописывает только ассистенту; неизвестный id — без изменений.
{
  const v0 = view([asst('a', 'Hel'), user('u')]);
  const v1 = reduce(v0, { type: 'delta', id: 'a', text: 'lo' });
  assert.equal((v1.items[0] as { text: string }).text, 'Hello');
  assert.ok(v1.lastEventAt);
  assert.equal(reduce(v0, { type: 'delta', id: 'u', text: 'x' }), v0, 'пользователю не дописывается');
  assert.equal(reduce(v0, { type: 'delta', id: 'zz', text: 'x' }), v0);
}

// item: новый — в конец, известный — на место; своё сообщение не считается событием модели.
{
  const v0 = view([user('a', '1')]);
  const v1 = reduce(v0, { type: 'item', item: user('b', '2') });
  assert.deepEqual(v1.items.map((i) => i.id), ['a', 'b']);
  assert.equal(v1.lastEventAt, undefined);
  const v2 = reduce(v1, { type: 'item', item: asst('a', 'x', '1') });
  assert.equal(v2.items[0].kind, 'assistant');
  assert.ok(v2.lastEventAt);
  // Элемент старше хвоста при недогруженном начале — пропускается.
  const v3 = view([user('m', '5')], 10);
  assert.equal(reduce(v3, { type: 'item', item: user('old', '1') }), v3);
}

// batch, removed, gone, prepend без дублей, restore.
{
  const v0 = view([user('a', '2'), user('b', '3')], 4);
  const v1 = reduce(v0, { type: 'batch', events: [{ type: 'removed', id: 'a' }, { type: 'state', state: state('waiting') }] });
  assert.deepEqual(v1.items.map((i) => i.id), ['b']);
  assert.equal(v1.state?.status, 'waiting');
  assert.equal(reduce(v0, { type: 'gone' }).gone, true);
  const v2 = reduce(v0, { type: 'prepend', page: { items: [user('z', '1'), user('a', '2')], older: 0 } });
  assert.deepEqual(v2.items.map((i) => i.id), ['z', 'a', 'b']);
  assert.equal(v2.older, 0);
  assert.equal(reduce(v0, { type: 'restore', view: EMPTY_VIEW }), EMPTY_VIEW);
}

// Снимок в пачке заменяет всё до него (очередь стрима сбрасывается в useSession), сам — поверх текущего.
{
  const v = reduce(view([user('a')]), { type: 'batch', events: [{ type: 'snapshot', state: state(), items: [user('x')] }, { type: 'item', item: user('y') }] });
  assert.deepEqual(v.items.map((i) => i.id), ['x', 'y']);
}

// Кэш: только хвост SNAPSHOT_KEEP, обрезанное — в older; вытесняются самые давние ленты.
{
  const many = Array.from({ length: SNAPSHOT_KEEP + 5 }, (_, i) => user(String(i)));
  const t = cacheTail(view(many, 2));
  assert.equal(t.items.length, SNAPSHOT_KEEP);
  assert.equal(t.items[0].id, '5');
  assert.equal(t.older, 7);
  const short = view([user('a')]);
  assert.equal(cacheTail(short), short);
  viewCache.clear();
  for (let i = 0; i < 10; i++) cacheView(`s${i}`, short);
  assert.equal(viewCache.size, 8);
  assert.ok(!viewCache.has('s0') && !viewCache.has('s1') && viewCache.has('s9'));
  cacheView('s2', short); // повторное открытие — снова свежая
  cacheView('s10', short);
  assert.ok(viewCache.has('s2') && !viewCache.has('s3'));
}

console.log('sessionView: ok');

// Живая лента долгой сессии: сверх LIVE_MAX верх срезается до LIVE_KEEP и уходит в older (догрузится).
{
  const many = Array.from({ length: LIVE_MAX }, (_, i) => user(String(i).padStart(4, '0')));
  const full = reduce(view(many, 3), { type: 'item', item: user('9999') });
  assert.equal(full.items.length, LIVE_KEEP);
  assert.equal(full.items.at(-1)?.id, '9999');
  assert.equal(full.older, 3 + LIVE_MAX + 1 - LIVE_KEEP);
  const under = reduce(view(many.slice(1), 0), { type: 'item', item: user('9999') });
  assert.equal(under.items.length, LIVE_MAX, 'до предела — без среза');
}
