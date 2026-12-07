import assert from 'node:assert/strict';
import { setupBannerText, type SetupStatus } from './setupText.ts';

const base: SetupStatus = {
  os: 'windows',
  canInstall: true,
  tools: [
    { key: 'git', label: 'Git', found: true, version: 'git version 2.47.0', hint: '' },
    { key: 'claude', label: 'Claude Code', found: false, hint: '' },
    { key: 'cliproxy', label: 'CLIProxyAPI', found: false, hint: '' },
  ],
  missing: ['claude', 'cliproxy'],
  run: { running: false, finished: false, lines: [] },
};

// Плашка: на Windows перечисляет недостающее.
assert.match(setupBannerText(base) ?? '', /Claude Code, CLIProxyAPI/);
// Молчит, где мастер не ставит сам, во время установки и когда всё есть.
assert.equal(setupBannerText({ ...base, os: 'linux', canInstall: false }), null);
assert.equal(setupBannerText({ ...base, run: { ...base.run, running: true } }), null);
assert.equal(setupBannerText({ ...base, missing: [] }), null);

console.log('setupText: ok');
