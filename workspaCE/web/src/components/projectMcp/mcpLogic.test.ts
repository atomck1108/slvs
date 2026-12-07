import assert from 'node:assert/strict';
import { blocking, buttonTone, parseTools, skillAddBody, skillSourceText } from './mcpLogic.ts';

const verdict = (status: string) => ({ status, findings: [] }) as never;
assert.equal(blocking(null), false);
assert.equal(blocking(verdict('safe')), false);
assert.equal(blocking(verdict('caution')), false);
assert.equal(blocking(verdict('running')), false);
for (const s of ['high', 'unchecked', 'error']) assert.equal(blocking(verdict(s)), true, s);

assert.deepEqual(parseTools(' a, b,, c ,'), ['a', 'b', 'c']);
assert.deepEqual(parseTools(''), []);

assert.equal(buttonTone(0, undefined), 'unknown');
assert.equal(buttonTone(0, ['ok', 'unknown']), 'ok');
assert.equal(buttonTone(0, []), 'ok');
assert.equal(buttonTone(0, ['ok', 'needs_env']), 'off');
assert.equal(buttonTone(0, ['needs_env', 'error']), 'bad');
assert.equal(buttonTone(2, ['ok']), 'bad');
assert.equal(buttonTone(1, undefined), 'bad');

assert.equal(skillSourceText({ kind: 'git', url: 'u', path: 'p', commit: '0123456789' } as never), 'u p 0123456');
assert.equal(skillSourceText({ kind: 'local', path: '/x' } as never), '/x');
assert.equal(skillSourceText({ kind: 'local' } as never), '');
assert.equal(skillSourceText({ kind: 'own' } as never), 'свой');

assert.deepEqual(skillAddBody({ url: '/home/s ', path: 'p', ref: 'r', name: ' ' }), { local_path: '/home/s', name: undefined });
assert.deepEqual(skillAddBody({ url: 'https://g', path: ' sub ', ref: '', name: 'n' }), { git_url: 'https://g', path: 'sub', ref: undefined, name: 'n' });
console.log('mcpLogic ok');
