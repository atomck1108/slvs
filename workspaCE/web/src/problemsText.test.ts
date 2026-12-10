import assert from 'node:assert/strict';
import { indicator, ISSUE_URL_MAX, issueLink, problemAction, reportBody, reportTitle, type ProblemItem, type ProblemReport } from './problemsText.ts';

const claude: ProblemItem = { id: 'tool:claude', level: 'error', kind: 'toolMissing', key: 'claude', label: 'Claude Code', hint: 'ставится в ~/.local/bin', installable: true };
const proxy: ProblemItem = { id: 'cliproxy', level: 'warn', kind: 'cliproxyDown' };
const update: ProblemItem = { id: 'update', level: 'info', kind: 'update', current: 'v1.0.0', latest: 'v1.1.0' };

const report = (over: Partial<ProblemReport> = {}): ProblemReport => ({
  repo: 'owner/mirror',
  version: 'v1.0.0',
  os: 'linux',
  arch: 'x86_64',
  build: 'dmg',
  items: [proxy],
  log: 'INFO started\nWARN cliproxy down',
  ...over,
});

// Индикатор: без проблем не виден; новая версия — сведение без числа; ошибка важнее предупреждения.
assert.equal(indicator([]), null);
assert.equal(indicator(undefined), null);
assert.deepEqual(indicator([update]), { count: 0, level: 'info' });
assert.deepEqual(indicator([proxy, update]), { count: 1, level: 'warn' });
assert.deepEqual(indicator([proxy, claude, update]), { count: 2, level: 'error' });

// Кнопки чинят сами.
assert.deepEqual(problemAction(claude), { label: 'Поставить', post: '/api/setup/install' });
assert.deepEqual(problemAction(proxy), { label: 'Перезапустить', post: '/api/cliproxy/admin/service', json: { action: 'restart' } });

// Отчёт: заголовок по первой проблеме, окружение, проблемы и журнал.
{
  const r = report();
  const body = reportBody(r);
  assert.equal(reportTitle(r), 'CLIProxy не отвечает (S.L.V.S. v1.0.0)');
  assert.match(body, /- ОС: linux x86_64/);
  assert.match(body, /\[предупреждение\] CLIProxy не отвечает/);
  assert.match(body, /WARN cliproxy down/);
  // Короткий — целиком в ссылке.
  const link = issueLink(r.repo, reportTitle(r), body);
  assert.equal(link.copy, false);
  assert.match(link.url ?? '', /^https:\/\/github\.com\/owner\/mirror\/issues\/new\?title=/);
  assert.match(decodeURIComponent((link.url ?? '').split('&body=')[1]), /WARN cliproxy down/);
}

// Длинный — в ссылке краткий (в пределах), полный в буфер.
{
  const r = report({ log: Array.from({ length: 200 }, (_, i) => `line ${i} ${'x'.repeat(60)}`).join('\n') });
  const link = issueLink(r.repo, reportTitle(r), reportBody(r));
  assert.equal(link.copy, true);
  assert.ok((link.url ?? '').length <= ISSUE_URL_MAX);
  const body = decodeURIComponent((link.url ?? '').split('&body=')[1]);
  assert.match(body, /скопирован в буфер/);
  assert.ok(!body.includes('line 199'));
}

// Без зеркала — только буфер.
assert.deepEqual(issueLink(null, 't', 'b'), { url: null, copy: true });

console.log('problemsText: ok');
