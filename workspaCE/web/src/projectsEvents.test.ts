import assert from 'node:assert/strict';
import { refreshesProjects } from './projectsEvents.ts';

assert.equal(refreshesProjects({ type: 'projects-changed' }), true);
assert.equal(refreshesProjects({ type: 'models-changed' }), false);
console.log('projectsEvents: ok');
