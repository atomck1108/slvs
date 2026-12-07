import assert from 'node:assert/strict';
import { refreshesCliproxy, refreshesModels } from './modelsEvents.ts';

// CLIProxy (пере)запущен, поднят сторожем, подключён BotHub — список моделей обновляется сам.
assert.equal(refreshesModels({ type: 'models-changed' }), true);
assert.equal(refreshesModels({ type: 'provider-health' }), true);
assert.equal(refreshesModels({ type: 'disk-changed', low: false }), false);
assert.equal(refreshesCliproxy({ type: 'models-changed' }), true);
assert.equal(refreshesCliproxy({ type: 'provider-health' }), false);
console.log('modelsEvents: ok');
