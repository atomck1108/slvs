import assert from 'node:assert/strict';
import { busyTitle } from './busyText.ts';

// По проектам: агенты и кураторы отдельно, нули не пишутся.
assert.equal(
  busyTitle({
    total: 9,
    projects: [
      { projectId: 'slvs', name: 'S.L.V.S.', agents: 2, curators: 1 },
      { projectId: 'acme', name: 'Acme', agents: 0, curators: 1 },
      { projectId: 'gears', name: 'Gearsmiths', agents: 5, curators: 0 },
    ],
  }),
  'Запросы в обработке: 9\nS.L.V.S.: 2 агента, 1 куратор\nAcme: 1 куратор\nGearsmiths: 5 агентов',
);
console.log('busyText: ok');
