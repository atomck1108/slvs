// Тесты чата куратора: `yarn test`.
import assert from 'node:assert/strict';
import { curatorSuccessor, followCuratorEvent, streamRetry } from './curatorChat.ts';

// Закрытый чат куратора без живой замены остаётся; с заменой — переход на неё.
assert.equal(curatorSuccessor({ onCurator: true, ended: true, selected: 's0', live: null }), null);
assert.equal(curatorSuccessor({ onCurator: true, ended: true, selected: 's0', live: 's1' }), 's1');
assert.equal(curatorSuccessor({ onCurator: true, ended: false, selected: 's0', live: 's1' }), null, 'живой чат не трогаем');
assert.equal(curatorSuccessor({ onCurator: false, ended: true, selected: 't0', live: 's1' }), null, 'чат задачи — не куратор');
assert.equal(curatorSuccessor({ onCurator: true, ended: true, selected: 's1', live: 's1' }), null);

// Событие новой сессии куратора.
const ev = { project: 'acme', sessionId: 's1', previous: 's0' };
assert.equal(followCuratorEvent(ev, { projectId: 'acme', boardMode: true, onCurator: true, selected: 's0' }), 's1');
assert.equal(followCuratorEvent(ev, { projectId: 'mega', boardMode: true, onCurator: true, selected: 's0' }), null, 'другой проект');
assert.equal(followCuratorEvent(ev, { projectId: 'acme', boardMode: true, onCurator: false, selected: 't0' }), null, 'открыт чат задачи');
assert.equal(followCuratorEvent(ev, { projectId: 'acme', boardMode: true, onCurator: false, selected: 's0' }), 's1', 'открыта прежняя сессия');
assert.equal(followCuratorEvent(ev, { projectId: 'acme', boardMode: false, onCurator: false, selected: 's0' }), null);
assert.equal(followCuratorEvent(ev, { projectId: 'acme', boardMode: true, onCurator: true, selected: 's1' }), null);

// Оборвавшийся поток: сеть и прокси — заново, «нет сессии» — завершена.
assert.equal(streamRetry(null), 'retry');
assert.equal(streamRetry(502), 'retry');
assert.equal(streamRetry(404), 'gone');
assert.equal(streamRetry(500), 'gone');

console.log('curatorChat: ok');
