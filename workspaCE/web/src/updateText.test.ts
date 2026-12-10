import assert from 'node:assert/strict';
import { isRelease, shortRef, updateKey, updateTitle } from './updateText.ts';

// Ветка заголовка: только локальные изменения — вопрос «обновить?»; только origin; то и другое.
assert.match(updateTitle(0, 2), /обновить\?.*2 коммита/);
assert.match(updateTitle(3, 0), /3 изменения$/);
assert.match(updateTitle(1, 1), /1 изменение; у вас свои правки \(1 коммит\) — обновление пойдёт задачей/);
// «Позже» сбрасывается новым локальным коммитом.
assert.notEqual(updateKey({ latest: 'a', head: 'b' }), updateKey({ latest: 'a', head: 'c' }));
// Версия готовой сборки не обрезается, коммит — до 7 знаков.
assert.equal(shortRef('0.1.12-3-gabc1234'), '0.1.12-3-gabc1234');
assert.equal(shortRef('abcdef0123456789'), 'abcdef0');
assert.ok(isRelease({ kind: 'nsis' }) && !isRelease({ kind: 'source' }) && !isRelease({}));
console.log('updateText: ok');
