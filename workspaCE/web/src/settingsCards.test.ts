import assert from 'node:assert/strict';
import { filterCards, SETTINGS_CARDS } from './components/settings/settingsCards.ts';

const ids = (q: string) => filterCards(SETTINGS_CARDS, q).map((c) => c.id);

assert.equal(ids('').length, SETTINGS_CARDS.length);
assert.deepEqual(ids('тема'), ['look']);
assert.ok(ids('Telegram').includes('telegram'), 'заголовок без учёта регистра');
assert.ok(ids('запасные').includes('failover'), 'ключевое слово из «Расширенного»');
assert.ok(ids('тёмная тема').includes('look'), 'все слова запроса');
assert.deepEqual(ids('такого нет'), []);
console.log('settingsCards.test ok');
