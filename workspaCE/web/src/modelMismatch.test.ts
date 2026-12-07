import assert from 'node:assert/strict';
import { modelMismatch, modelRouteOf } from './modelMismatch.ts';

assert.equal(modelRouteOf('opus'), 'claude');
assert.equal(modelRouteOf('cursor/claude-4.5-sonnet'), 'cursor');
assert.equal(modelRouteOf('anthropic/claude-sonnet-4.5'), 'bothub');
assert.equal(modelMismatch({ model: 'opus' }), null);
assert.equal(modelMismatch({ model: 'opus', launchModel: 'opus' }), null);
assert.ok(modelMismatch({ model: 'claude-opus-5-5', launchModel: 'cursor/gpt-5' })?.includes('cursor/gpt-5'));
assert.ok(modelMismatch({ model: 'opus', reportedModel: 'cursor/claude-4.5-sonnet' })?.startsWith('Запросы уходят на cursor/'));
// BotHub отвечает своим id на bothub/… — не расхождение.
assert.equal(modelMismatch({ model: 'bothub/claude-opus-5.5', reportedModel: 'anthropic/claude-opus-5.5' }), null);
console.log('modelMismatch: ok');
