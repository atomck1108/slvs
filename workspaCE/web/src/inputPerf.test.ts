// Ввод в поле Claude не должен стоить кадра React: поле неуправляемое (текст в DOM), композер
// перерисовывается только на пусто/непусто, высота поля — раз в кадр. См. README «Производительность ввода».
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { TYPING_IDLE_MS, afterTyping, noteTyping, typingNow } from './typing.ts';

const root = dirname(fileURLToPath(import.meta.url));
const panel = readFileSync(join(root, 'components/ClaudePanel.tsx'), 'utf8');
// Части панели — в components/claude-panel/: композер, лента, шапка (план над лентой).
const part = (name: string) => readFileSync(join(root, 'components/claude-panel', name), 'utf8');
const composerSrc = part('Composer.tsx');
const chatLogSrc = part('ChatLog.tsx');
const headSrc = part('PanelHead.tsx');
const start = composerSrc.indexOf('function Composer(');
assert.ok(start > 0, 'Composer в claude-panel/Composer.tsx');
const end = composerSrc.indexOf('\nfunction ', start + 1);
const composer = composerSrc.slice(start, end > 0 ? end : undefined);
const textarea = composer.slice(composer.indexOf('<textarea'), composer.indexOf('/>', composer.indexOf('<textarea')));
assert.ok(textarea.includes('defaultValue'), 'поле ввода композера — неуправляемое (defaultValue)');
assert.ok(!/\svalue=\{/.test(textarea), 'у поля ввода композера нет value={…}: каждое нажатие стало бы рендером React');
assert.ok(!/useState\(''\)/.test(composer), 'текст композера не хранится в состоянии React');
assert.ok(/requestAnimationFrame\(\(\) => fitHeight\(\)\)/.test(composer), 'высота поля подгоняется раз в кадр');
// Регрессия ноября: сброс height=auto (вторая раскладка поля) на каждом Backspace — 7–9 мс нажатия, под
// нагрузкой секунды отставания и потерянные Backspace. Ужимается только после паузы в стирании.
const fit = composer.slice(composer.indexOf('const fitHeight'), composer.indexOf('const scheduleFit'));
assert.match(fit, /if \(!len \|\| shrink\) el\.style\.height = 'auto';/, 'сброс высоты — только пустое поле или пауза в стирании');
assert.match(fit, /setTimeout\([\s\S]*SHRINK_MS\)/, 'ужатие поля — после паузы SHRINK_MS');

// Границы memo: стрим, события панели и таймеры не перерисовывают композер, ленту и план целиком.
// Регрессия ноября: план в каждом чате и чип трат добавили рендеры панели на каждое событие во время ввода.
assert.match(panel, /export const ClaudePanel = memo\(/, 'ClaudePanel под memo: рендер App (тики, тосты) не пересобирает панель');
assert.match(composerSrc, /export const Composer = memo\(function Composer\(/, 'Composer под memo');
assert.match(chatLogSrc, /export const ChatLog = memo\(function ChatLog\(/, 'ChatLog под memo');
const plan = readFileSync(join(root, 'components/AgentPlan.tsx'), 'utf8');
assert.match(plan, /export const AgentPlan = memo\(function AgentPlan\(/, 'AgentPlan под memo');
/** JSX-элемент `<Name … />` из исходника панели (все вхождения). */
function jsxOf(src: string, name: string): string[] {
  const out: string[] = [];
  for (let i = src.indexOf(`<${name}\n`); i >= 0; i = src.indexOf(`<${name}\n`, i + 1)) out.push(src.slice(i, src.indexOf('/>', i)));
  return out;
}
for (const name of ['Composer', 'AgentPlan', 'ChatLog']) {
  const uses = jsxOf(panel + headSrc, name);
  assert.ok(uses.length > 0, `<${name}> в ClaudePanel`);
  for (const u of uses) {
    assert.ok(!/=\{\s*\(?[\w\s,:]*\)?\s*=>/.test(u), `<${name}>: стрелочная функция в пропсах ломает memo:\n${u}`);
    assert.ok(!/:\s*\[\]\s*\}/.test(u) && !/=\{\s*\[\]\s*\}/.test(u), `<${name}>: новый [] в пропсах ломает memo:\n${u}`);
  }
}
// Перечитывание по событиям панели ждёт конца ввода.
const app = readFileSync(join(root, 'app/useDeskTicks.ts'), 'utf8');
for (const setter of ['setSessionsTick', 'setUsageTick', 'setTick'])
  assert.match(app, new RegExp(`afterTyping\\('app:[a-z]+', \\(\\) => ${setter}\\(`), `App: ${setter} по событию — через afterTyping`);
assert.match(plan, /useVisibleInterval\(bump,/, 'AgentPlan: таймер плана — через afterTyping');

// CSS: поле ввода — граница раскладки (нажатие не раскладывает окно), над полем нет области прокрутки.
// styles.css — только @import файлов областей (styles/*.css); читаем их в том же порядке.
const css = [...readFileSync(join(root, 'styles.css'), 'utf8').matchAll(/@import '([^']+)';/g)]
  .map((m) => readFileSync(join(root, m[1]), 'utf8'))
  .join('');
const rule = (sel: string) => css.match(new RegExp(`(?:^|\\n)${sel.replace(/[.*]/g, '\\$&')} \\{([^}]*)\\}`))?.[1] ?? '';
assert.match(rule('.composer-box textarea'), /contain:\s*strict/, 'у поля ввода contain: strict');
assert.match(rule('.composer-box textarea'), /min-height:/, 'пустое поле с contain — высотой в строку (min-height)');
assert.ok(!/overflow/.test(rule('.qa-chips')), 'быстрые действия над полем переносятся, а не прокручиваются (вне сенсорного экрана)');

// Метка «печатают» без DOM (тесты в node): работает и не трогает document.
const t0 = 1_000_000;
assert.equal(typingNow(t0), false);
noteTyping(t0);
assert.equal(typingNow(t0 + TYPING_IDLE_MS - 1), true);
assert.equal(typingNow(t0 + TYPING_IDLE_MS + 1), false);

// afterTyping: без ввода — сразу; во время ввода — один раз на ключ после конца серии нажатий.
let ran = 0;
afterTyping('k', () => ran++, t0 + TYPING_IDLE_MS + 10);
assert.equal(ran, 1, 'без ввода — сразу');
noteTyping();
let deferredRuns = 0;
afterTyping('k', () => deferredRuns++);
afterTyping('k', () => (deferredRuns += 10));
assert.equal(deferredRuns, 0, 'во время ввода — отложено');
await new Promise((r) => setTimeout(r, TYPING_IDLE_MS + 300));
assert.equal(deferredRuns, 10, 'после ввода — только последнее по ключу, один раз');

console.log('inputPerf ok');
process.exit(0);
