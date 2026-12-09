// Траты всего приложения: форматирование и стопки графика (`yarn test`).
import assert from 'node:assert/strict';
import { labelStep, niceMax, OTHER, percent, rub, stackOf, stackSeries, usd, usdTick } from './spend.ts';

assert.equal(usd(12.2), '$12.20');
assert.equal(usd(0), '$0');
assert.equal(usd(0.004), '<$0.01');
assert.equal(usd(-0.5), '−$0.50');
assert.equal(usd(1234.4), '$1,234');
assert.equal(usdTick(250), '$250');
assert.equal(usdTick(12.5), '$12.5');
assert.equal(usdTick(5000), '$5,000');
assert.equal(usdTick(0.25), '$0.25');
assert.equal(usdTick(-2.5), '−$2.5');
assert.equal(rub(10, null), null);
assert.equal(rub(10, 92.5)?.replace(/\s/g, ' '), '≈ 925 ₽');
assert.equal(percent(11.6 / 23.5), '49 %');
assert.equal(percent(0.004), '0,4 %');
assert.equal(percent(null), '—');

// До семи рядов — все со своим цветом, без нулевых; больше — шесть дорогих и «Прочее».
const items = (n: number) => Array.from({ length: n }, (_, i) => ({ key: `k${i}`, label: `K${i}`, cost: n - i }));
assert.deepEqual(stackSeries([...items(3), { key: 'z', label: 'Z', cost: 0 }]).map((s) => s.key), ['k0', 'k1', 'k2']);
const nine = stackSeries(items(9));
assert.deepEqual(nine.map((s) => s.key), ['k0', 'k1', 'k2', 'k3', 'k4', 'k5', OTHER]);
// «Прочее» в отрезке — сумма рядов не из стопки; сумма частей равна тратам отрезка.
const parts = stackOf({ k0: 1, k6: 0.5, k8: 0.25, k1: 0 }, nine);
assert.deepEqual(parts, [{ key: 'k0', value: 1 }, { key: OTHER, value: 0.75 }]);

assert.equal(niceMax(0), 1);
assert.equal(niceMax(9.5), 10);
assert.equal(niceMax(1.7), 2);
assert.equal(niceMax(0.23), 0.25);
assert.equal(niceMax(420), 500);
assert.equal(labelStep(30, 600), 3);
assert.equal(labelStep(7, 600), 1);
console.log('spend ok');
