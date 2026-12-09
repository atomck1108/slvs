import assert from 'node:assert/strict';
import { updateKey, updateTitle } from './updateText.ts';

// Ветка заголовка: только локальные изменения — вопрос «обновить?»; только origin; то и другое.
assert.match(updateTitle(0, 2), /обновить\?.*2 коммита/);
assert.match(updateTitle(3, 0), /3 изменения$/);
assert.match(updateTitle(1, 1), /1 изменение; у вас свои правки \(1 коммит\) — обновление пойдёт задачей/);
// «Позже» сбрасывается новым локальным коммитом.
assert.notEqual(updateKey({ latest: 'a', head: 'b' }), updateKey({ latest: 'a', head: 'c' }));
console.log('updateText: ok');
