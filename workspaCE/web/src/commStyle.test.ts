import assert from 'node:assert/strict';
import { effectiveStyle, readStyle, styleBody } from './commStyle.ts';

assert.deepEqual(readStyle(undefined), { curator: '', agents: '' });
assert.deepEqual(readStyle({ curator: 'кратко', agents: 3 }), { curator: 'кратко', agents: '' });

assert.equal(styleBody('  ', ''), null, 'пусто — ключ убрать');
assert.deepEqual(styleBody(' кратко ', ''), { curator: 'кратко' });
assert.deepEqual(styleBody('кратко', 'подробно'), { curator: 'кратко', agents: 'подробно' });

assert.deepEqual(effectiveStyle(null, null), { curator: '', agents: '' });
assert.deepEqual(effectiveStyle({ curator: 'кратко' }, null), { curator: 'кратко', agents: 'кратко' }, 'агентам — как куратору');
assert.deepEqual(effectiveStyle({ curator: 'кратко', agents: 'подробно' }, { curator: 'на ты' }), { curator: 'кратко', agents: 'подробно' });
assert.deepEqual(effectiveStyle(null, { curator: 'на ты', agents: 'сухо' }), { curator: 'на ты', agents: 'сухо' });
assert.deepEqual(effectiveStyle({ curator: 'кратко' }, { agents: 'сухо' }), { curator: 'кратко', agents: 'кратко' }, 'проект важнее общего');

console.log('commStyle: ok');
