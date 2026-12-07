import assert from 'node:assert/strict';
import { loopDetail } from './loopGuard.ts';

const a = { kind: 'tool' as const, count: 3, what: 'Bash: git status', autoInterruptAt: 5, interrupted: false, at: 't' };
// Ход идёт — когда прервётся сам; уже прерван — так и сказано; автопрерывание выключено — ни слова о нём.
assert.ok(loopDetail(a, true).includes('прервётся сам на 5-м повторе'));
assert.ok(loopDetail({ ...a, interrupted: true, count: 5 }, false).includes('ход прерван защитой'));
assert.ok(!loopDetail({ ...a, autoInterruptAt: 0 }, true).includes('прервётся'));
assert.ok(loopDetail({ ...a, kind: 'empty' }, false).startsWith('пустые результаты'));
console.log('loopGuard: ok');
