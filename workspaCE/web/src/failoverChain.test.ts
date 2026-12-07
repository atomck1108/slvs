import assert from 'node:assert/strict';
import { GROUP_SHOWN, GROUPS, groupByProvider, isBothubEntry, moveItem, paidTrap, providerKey, providerTotals, skipReasons, visibleChain } from './failoverChain.ts';

// Перетаскивание: элемент встаёт на место цели, остальные сдвигаются.
assert.deepEqual(moveItem(['opus', 'cursor/*', 'bothub/*', '*'], 3, 0), ['*', 'opus', 'cursor/*', 'bothub/*']);
assert.deepEqual(moveItem(['a', 'b', 'c'], 0, 2), ['b', 'c', 'a']);
// Вне списка или на то же место — без изменений (тот же массив: без лишнего сохранения).
const same = ['a', 'b'];
assert.equal(moveItem(same, 1, 1), same);
assert.equal(moveItem(same, 0, 5), same);

// В выборе моделей маршрут BotHub раньше Cursor (решение владельца).
assert.ok(GROUPS.findIndex((g) => g.value === 'bothub/*') < GROUPS.findIndex((g) => g.value === 'cursor/*'));

// Раскрытая цепочка: подряд идущие модели провайдера — одна группа, на виду не больше десятка.
assert.equal(providerKey('cursor/gpt-5'), 'cursor');
assert.equal(providerKey('opus'), 'claude');
assert.equal(providerKey('gpt-5'), 'other');
const cursor = Array.from({ length: 214 }, (_, i) => ({ id: `cursor/m-${i}`, reason: i % 2 ? 'квота' : null }));
const groups = groupByProvider([{ id: 'opus', reason: null }, ...cursor, { id: 'bothub/gpt-5', reason: 'оплата' }]);
assert.deepEqual(
  groups.map((g) => [g.key, g.label, g.shown.length, g.hidden.length, g.available]),
  [
    ['claude', 'Claude (подписка)', 1, 0, 1],
    ['cursor', 'Cursor', GROUP_SHOWN, 204, 107],
    ['bothub', 'BotHub', 1, 0, 0],
  ],
);
assert.equal(groups[1].shown[0].id, 'cursor/m-0', 'порядок цепочки сохранён');
// Провайдер, встреченный снова после другого, — новая группа (порядок переключения важнее).
assert.equal(groupByProvider([{ id: 'cursor/a', reason: null }, { id: 'opus', reason: null }, { id: 'cursor/b', reason: null }]).length, 3);
assert.deepEqual(providerTotals([{ id: 'cursor/a' }, { id: 'cursor/b' }, { id: 'sonnet' }]), { cursor: 2, claude: 1 });


// Причины пропуска видны строкой: по причине — модели, порядок цепочки.
assert.deepEqual(
  skipReasons([
    { id: 'opus', reason: 'Claude остановлен на пороге лимита' },
    { id: 'bothub/a', reason: 'оплата по факту' },
    { id: 'cursor/x', reason: null },
    { id: 'bothub/b', reason: 'оплата по факту' },
  ]),
  [
    { reason: 'Claude остановлен на пороге лимита', ids: ['opus'] },
    { reason: 'оплата по факту', ids: ['bothub/a', 'bothub/b'] },
  ],
);
// Ловушка: BotHub в цепочке без согласия (встроенная) и allowPaid выключен.
const chains = [
  { role: 'default', hasBothub: true, paidConsent: true },
  { role: 'task', hasBothub: true, paidConsent: false },
  { role: 'curator', hasBothub: false, paidConsent: false },
];
assert.deepEqual(paidTrap({ allowPaid: false, chains }), ['task']);
assert.deepEqual(paidTrap({ allowPaid: true, chains }), []);

console.log('failoverChain: ok');

// BotHub не настроен — встроенная `bothub/*` и модели BotHub в цепочке не видны; настроен — всё как есть.
{
  const chain = ['opus', 'cursor/*', 'bothub/*', 'bothub/gpt-5', '*'];
  assert.deepEqual(visibleChain(chain, false), ['opus', 'cursor/*', '*']);
  assert.deepEqual(visibleChain(chain, true), chain);
  assert.equal(isBothubEntry('BotHub/claude-sonnet'), true);
  assert.equal(isBothubEntry('cursor/gpt-5'), false);
}
