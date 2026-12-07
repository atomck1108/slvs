// Плавный режим анимаций (motion.ts) и частота кадров аватара (companion/stage.ts).
import assert from 'node:assert/strict';
import { smoothFrom } from './motion.ts';

// Не в окне (браузер, телефон) — плавно.
assert.equal(smoothFrom({ setting: 'auto', running: null }), true);
// Окно рисует через GPU — плавно; DMA-BUF или композитинг выключены — экономно.
assert.equal(smoothFrom({ setting: 'auto', running: { effective: 'system', smooth: true } }), true);
assert.equal(smoothFrom({ setting: 'auto', running: { effective: 'env', smooth: false } }), false);
assert.equal(smoothFrom({ setting: 'dmabuf-off', running: { effective: 'dmabuf-off', smooth: false } }), false);
// Старый сервер без поля smooth, ошибка, мусор — экономно (как было).
assert.equal(smoothFrom({ setting: 'auto', running: { effective: 'system' } }), false);
assert.equal(smoothFrom(null), false);
assert.equal(smoothFrom({}), false);

console.log('motion ok');
