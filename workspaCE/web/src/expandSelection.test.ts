// Тесты expandSelection: `yarn test` (tsx, без тестового фреймворка).
import assert from 'node:assert/strict';
import { expandSelection } from './expandSelection.ts';

let failed = 0;
function test(name: string, fn: () => void): void {
  try {
    fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n${e instanceof Error ? e.message : String(e)}`);
  }
}

/** Все шаги от каретки `|` до всего текста — как подстроки. */
function steps(marked: string, n = 20): string[] {
  const at = marked.indexOf('|');
  const text = marked.slice(0, at) + marked.slice(at + 1);
  const out: string[] = [];
  let [s, e] = [at, at];
  for (let i = 0; i < n; i++) {
    const [a, b] = expandSelection(text, s, e);
    if (a === s && b === e) break;
    out.push(text.slice(a, b));
    [s, e] = [a, b];
  }
  return out;
}

test('слово, путь, токен, строка, весь текст', () => {
  assert.deepEqual(steps('run x=src/sc|ripts/main.gd; y'), [
    'scripts',
    'src/scripts/main.gd',
    'x=src/scripts/main.gd',
    'run x=src/scripts/main.gd; y',
  ]);
});

test('кириллица — тоже слово', () => {
  assert.deepEqual(steps('Привет, ми|р_2 вокруг').slice(0, 2), ['мир_2', 'Привет, мир_2 вокруг']);
});

test('кавычки: содержимое, затем с кавычками', () => {
  assert.deepEqual(steps('say "hello wo|rld" now').slice(0, 3), ['world', 'hello world', '"hello world"']);
});

test('вложенные скобки по уровням', () => {
  assert.deepEqual(steps('f(a, g(b|c), d)'), ['bc', '(bc)', 'g(bc)', 'a, g(bc), d', '(a, g(bc), d)', 'f(a, g(bc), d)']);
});

test('строка без отступа, строка, абзац, весь текст', () => {
  const text = 'первый абзац\n\n  вторая строка\nтретья\n\nконец';
  assert.deepEqual(steps(text.replace('вторая', 'вто|рая')), [
    'вторая',
    'вторая строка',
    '  вторая строка',
    '  вторая строка\nтретья',
    text,
  ]);
});

test('каретка в пустом тексте и выделение всего', () => {
  assert.deepEqual(expandSelection('', 0, 0), [0, 0]);
  assert.deepEqual(expandSelection('abc', 0, 3), [0, 3]);
  assert.deepEqual(expandSelection('abc', 3, 3), [0, 3]);
});

test('каретка между пробелами — строка', () => {
  assert.deepEqual(expandSelection('ab  cd', 3, 3), [0, 6]);
});

test('выделение задом наперёд нормализуется', () => {
  assert.deepEqual(expandSelection('foo bar', 6, 4), [4, 7]);
});

if (failed > 0) {
  console.log(`\n${failed} тест(ов) не прошли`);
  process.exit(1);
}
console.log('\nвсе тесты expandSelection прошли');
