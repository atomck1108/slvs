// Тесты modelFamily: `yarn test`.
import assert from 'node:assert/strict';
import { agentLabel, agentName, isClaudeSubscription, modelFamily, modelKind, modelRoute, noticeText } from './agent.ts';

const label = (p: string) => ({ claude: 'Claude', openai: 'OpenAI', cursor: 'Cursor', bothub: 'Bothub', gemini: 'Gemini' })[p] ?? p;
const cases: [string | null, string][] = [
  [null, 'claude'],
  ['opus', 'claude'],
  ['claude-opus-5', 'claude'],
  ['cursor/gpt-5', 'cursor'],
  ['bothub/deepseek-v4', 'bothub'],
  ['bothub/claude-sonnet-5', 'bothub'],
  ['gpt-5-codex', 'openai'],
  ['gemini-3-pro', 'gemini'],
  ['qwen3-coder', 'qwen'],
  ['deepseek-v4', 'other'],
];
for (const [model, want] of cases) assert.equal(modelFamily(model), want, String(model));
// Список CLIProxy главнее эвристики.
assert.equal(modelFamily('auto', [{ id: 'auto', provider: 'openai' } as never]), 'openai');
assert.equal(agentName(modelFamily('cursor/gpt-5'), label), 'Cursor');
assert.equal(agentName(modelFamily('deepseek-v4'), label), 'Агент');
// Заметка о продолжении — с семейством модели сессии.
assert.equal(noticeText('Сессия продолжена: Claude помнит разговор выше.', 'Cursor'), 'Сессия продолжена: Cursor помнит разговор выше.');
assert.equal(noticeText('Claude помнит всё', 'Cursor'), 'Claude помнит всё');
// Семейство и маршрут — разные вещи: Claude через BotHub — это Claude, но не подписка.
assert.equal(modelKind('bothub/claude-opus-5.5'), 'claude');
assert.equal(modelKind('cursor/gpt-5'), 'openai');
assert.equal(modelKind('bothub/deepseek-v4'), 'bothub');
assert.equal(modelRoute('bothub/claude-opus-5.5'), 'bothub');
assert.equal(modelRoute('anthropic/claude-opus-5.5'), null);
assert.equal(agentLabel('bothub/claude-opus-5.5', undefined, label), 'Claude · Bothub');
assert.equal(agentLabel('cursor/claude-4.5-sonnet', undefined, label), 'Claude · Cursor');
assert.equal(agentLabel('bothub/deepseek-v4', undefined, label), 'Bothub');
assert.equal(agentLabel('claude-sonnet-4-5', undefined, label), 'Claude');
assert.equal(agentLabel(null, undefined, label), 'Claude');
for (const m of [null, 'claude-sonnet-4-5', 'claude-fable-5-2', 'opus', 'default']) assert.ok(isClaudeSubscription(m), String(m));
for (const m of ['bothub/claude-opus-5.5', 'cursor/claude-4.5-sonnet', 'anthropic/claude-opus-5.5', 'gpt-5']) assert.ok(!isClaudeSubscription(m), m);
console.log('все тесты modelFamily прошли');
