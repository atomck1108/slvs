import assert from 'node:assert/strict';
import { setupBanner, type SetupStatus, type SetupTool } from './setupText.ts';

const t = (key: string, found: boolean, installable: boolean, optional = false): SetupTool => ({
  key,
  label: key,
  found,
  hint: `hint-${key}`,
  installable,
  optional,
});
const base: SetupStatus = {
  os: 'linux',
  canInstall: true,
  tools: [t('git', true, false), t('claude', false, true), t('gh', false, false, true)],
  missing: ['claude'],
  run: { running: false, finished: false, lines: [] },
};

// Не хватает Claude Code на Linux: плашка с кнопкой, необязательный gh не упомянут.
const b = setupBanner(base);
assert.equal(b?.canInstall, true);
assert.match(b?.text ?? '', /не хватает: claude\.$/);
// Чего мастер не ставит на этой ОС — подсказка вместо кнопки.
const manual = setupBanner({ ...base, tools: [t('git', false, false), t('claude', true, true)], missing: ['git'] });
assert.equal(manual?.canInstall, false);
assert.match(manual?.text ?? '', /git: hint-git/);
// Идёт установка — её ход, без кнопки.
const run = setupBanner({ ...base, run: { running: true, finished: false, lines: ['Claude Code: официальный установщик…'] } });
assert.equal(run?.running, true);
assert.match(run?.text ?? '', /официальный установщик/);
// Всё обязательное есть — молчит.
assert.equal(setupBanner({ ...base, tools: [t('claude', true, true), t('gh', false, false, true)], missing: [] }), null);

console.log('setupText: ok');
