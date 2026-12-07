import assert from 'node:assert/strict';
import { connectError, connectSummary } from './bothubConnect.ts';
import { modelKind, modelRoute } from './agent.ts';
import type { ModelEntry } from '../../shared/types.ts';

// Итог с сервера: число моделей в выборе — обычная строка, «их нет» — предупреждение.
assert.deepEqual(
  connectSummary({ ok: true, providerAdded: true, report: { total: 48 }, summary: 'Провайдер BotHub добавлен: в выборе модели — 48', warning: false }),
  { text: 'Провайдер BotHub добавлен: в выборе модели — 48', error: false },
);
assert.equal(connectSummary({ ok: true, providerAdded: false, report: { total: 5 }, summary: 'нет в выборе', warning: true }).error, true);
// Старый сервер без строки — число из отчёта, ноль — ошибка.
assert.equal(connectSummary({ ok: true, providerAdded: true, report: { total: 0 } }).error, true);
assert.match(connectSummary({ ok: true, providerAdded: false, report: { total: 7 } }).text, /Ключ BotHub обновлён, моделей в провайдере: 7/);

// Ошибка — с кодом шага, чтобы прислать одну строку.
assert.equal(connectError('нет ключа управления', 'no-management-key'), 'нет ключа управления (код: no-management-key)');
assert.equal(connectError('что-то'), 'что-то');

// Модель BotHub без префикса (старый провайдер, `owned_by: bothub`): сервер отдал группу bothub —
// значок и маршрут Bothub, а не учётка OpenAI; одноимённая модель учётки — своя.
const entry = (id: string, provider: string): ModelEntry => ({
  id,
  label: null,
  provider,
  ownedBy: provider,
  accounts: [],
  available: true,
  source: 'proxy',
});
const list = [entry('gpt-5.5', 'openai'), entry('bothub/gpt-5.5', 'bothub'), entry('deepseek-v4', 'bothub')];
assert.equal(modelRoute('bothub/gpt-5.5', list), 'bothub');
assert.equal(modelRoute('gpt-5.5', list), null);
assert.equal(modelRoute('deepseek-v4', list), 'bothub');
assert.equal(modelKind('bothub/gpt-5.5', list), 'openai');

console.log('bothubConnect: ok');
