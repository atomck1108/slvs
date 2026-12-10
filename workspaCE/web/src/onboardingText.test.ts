import assert from 'node:assert/strict';
import { shouldOpenWizard } from './onboardingText.ts';

// Чистый профиль: своих проектов нет, мастер не пройден — открыть.
assert.equal(shouldOpenWizard({ projects: 0, done: false }), true);
// Пройден или пропущен — сам больше не открывается.
assert.equal(shouldOpenWizard({ projects: 0, done: true }), false);
// Свои проекты уже есть (обновление со старой версии) — не открывается, даже без флага.
assert.equal(shouldOpenWizard({ projects: 2, done: false }), false);
// Пока не загружено — не решаем.
assert.equal(shouldOpenWizard(null), false);

console.log('onboardingText: ok');
