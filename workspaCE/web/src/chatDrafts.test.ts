// Черновики чатов: какой черновик задачи доски больше не нужен (задача в Done или удалена).
import assert from 'node:assert/strict';
import { draftId, parseDraftId, staleBoardDrafts } from './chatDrafts.ts';

const cur = draftId('slvs', null);
const live = draftId('slvs', 'board:a1');
const done = draftId('slvs', 'board:b2');
const gone = draftId('slvs', 'board:c3');
const other = draftId('demo', 'board:c3');
const redmine = draftId('slvs', '12345');
assert.deepEqual(parseDraftId(cur), { project: 'slvs', key: null });
assert.deepEqual(parseDraftId(live), { project: 'slvs', key: 'board:a1' });

const tasks = [
  { id: 'a1', status: 'running' as const },
  { id: 'b2', status: 'done' as const },
];
assert.deepEqual(staleBoardDrafts([cur, live, done, gone, other, redmine], 'slvs', tasks), [done, gone], 'Done и удалённые — в сторону; куратор, Redmine и другой проект не трогаются');
console.log('chatDrafts: ok');
