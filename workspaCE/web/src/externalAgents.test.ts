import assert from 'node:assert/strict';
import { externalSource, mcpAddCommand, projectsLabel } from './externalAgents.ts';

// Команда из карточки — ровно та, что ждёт Claude Code.
assert.equal(
  mcpAddCommand('http://127.0.0.1:8787/mcp/external', 'slvs_ext_abc'),
  'claude mcp add --transport http slvs http://127.0.0.1:8787/mcp/external --header "Authorization: Bearer slvs_ext_abc"',
);
assert.ok(mcpAddCommand('http://x/mcp/external', 't', 'desk').includes(' desk http://x/mcp/external '));

// Источник задачи внешнего агента — имя токена; остальные источники — нет.
assert.equal(externalSource('external:claude-term'), 'claude-term');
assert.equal(externalSource('external:'), null);
assert.equal(externalSource('curator'), null);
assert.equal(externalSource(undefined), null);

// Допущенные проекты.
const projects = [{ id: 'slvs', name: 'S.L.V.S.' }];
assert.equal(projectsLabel([], projects), 'все проекты');
assert.equal(projectsLabel(['slvs', 'gone'], projects), 'S.L.V.S., gone');

console.log('externalAgents ok');
