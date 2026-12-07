import assert from 'node:assert/strict';
import type { DeskEvent } from '../../../shared/types.ts';
import { bumpsProjectTick } from './deskTickEvents.ts';

const open = 'slvs';
const bumps = (e: DeskEvent, project: string | undefined = open) => bumpsProjectTick(e, project);

// События доски и задач открытого проекта — перечитать.
assert.equal(bumps({ type: 'tasks-changed', source: 'board', project: open }), true);
assert.equal(bumps({ type: 'tasks-changed', source: 'vault' }), true, 'без проекта — касается всех');
assert.equal(bumps({ type: 'board-changed', project: open, connected: true }), true);
assert.equal(bumps({ type: 'board-pulse', project: open, task: 't', number: 1, title: 'x', kind: 'done' }), true);
assert.equal(bumps({ type: 'curator-session', project: open, sessionId: 's' }), true);
assert.equal(bumps({ type: 'projects-changed' }), true, 'конфиг доски в конфиге проектов');

// Другой проект — нет.
assert.equal(bumps({ type: 'tasks-changed', source: 'claude', project: 'other' }), false);
assert.equal(bumps({ type: 'board-pulse', project: 'other', task: 't', number: 1, title: 'x', kind: 'idle' }), false);
assert.equal(bumps({ type: 'board-changed', project: 'other', connected: true }, undefined), false);

// События без поля project, не про доску, — не перечитывают доску.
const unrelated: DeskEvent[] = [
  { type: 'approval-resolved', id: 'a', sessionId: 's', state: 'allowed', by: null, at: null },
  { type: 'claude-stop' },
  { type: 'model-failover' },
  { type: 'models-changed' },
  { type: 'provider-health' },
  { type: 'companion-changed' },
  { type: 'sessions-changed' },
  { type: 'mcp-changed', project: open },
];
for (const e of unrelated) assert.equal(bumps(e), false, e.type);

console.log('deskTickEvents: ok');
