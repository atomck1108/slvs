// Двуязычный интерфейс: у каждого ключа словаря есть ru и en (с теми же {параметрами} и нужными
// формами множественного числа), и в коде web нет кириллицы вне словарей — кроме комментариев,
// тестов, кода только приватной сборки и строк с пометкой `i18n-ok` (например, разбор
// русского ответа сервера или раскладки клавиатуры).
import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { AREAS, type Msg } from './dict/index.ts';
import { langOf, pluralForm, setLang, t, tIn, type Key } from './index.ts';

const src = join(dirname(fileURLToPath(import.meta.url)), '..');
const CYR = /[А-Яа-яЁё]/;

// ---------- словари ----------

function params(m: Msg): string[] {
  const texts = typeof m === 'string' ? [m] : Object.values(m).filter((v): v is string => typeof v === 'string');
  return [...new Set(texts.flatMap((s) => [...s.matchAll(/\{(\w+)\}/g)].map((x) => x[1])))].sort();
}

const seen = new Map<string, string>();
for (const [area, d] of Object.entries(AREAS)) {
  const ru = d.ru as Record<string, Msg>;
  const en = d.en as Record<string, Msg>;
  assert.deepEqual(Object.keys(en).sort(), Object.keys(ru).sort(), `${area}: ключи en и ru не совпадают`);
  for (const [key, r] of Object.entries(ru)) {
    const e = en[key];
    assert.ok(key.startsWith(`${area}.`), `${area}: ключ ${key} без префикса области`);
    assert.ok(!seen.has(key), `${key} есть и в ${seen.get(key)}, и в ${area}`);
    seen.set(key, area);
    assert.equal(typeof r, typeof e, `${key}: в одном языке множественное число, в другом — нет`);
    if (typeof r === 'string' && typeof e === 'string') {
      assert.ok(r.trim() || !e.trim(), `${key}: пустой ru`);
      assert.ok(e.trim() || !r.trim(), `${key}: пустой en`);
      assert.ok(!CYR.test(e), `${key}: кириллица в en: ${e}`);
    }
    if (typeof r === 'object' && typeof e === 'object') {
      assert.ok(r.one && r.few && r.many, `${key}: ru нужны one, few, many`);
      assert.ok(e.one && e.other, `${key}: en нужны one и other`);
      assert.ok(!Object.values(e).some((v) => CYR.test(String(v))), `${key}: кириллица в en`);
    }
    if (params(r).join() !== params(e).join()) {
      // {n} в форме «one» можно опустить («одна задача» / «one task»): сравниваем без n.
      const strip = (p: string[]) => p.filter((x) => x !== 'n').join();
      assert.equal(strip(params(e)), strip(params(r)), `${key}: разные параметры ru ${params(r)} и en ${params(e)}`);
    }
  }
}
assert.ok(seen.size > 0, 'словари пусты');

// ---------- t(), множественное число, язык по локали ----------

assert.equal(langOf('ru-RU'), 'ru');
assert.equal(langOf('ru'), 'ru');
assert.equal(langOf('en-US'), 'en');
assert.equal(langOf('de'), 'en');
assert.equal(langOf(''), 'en');
assert.deepEqual([1, 2, 5, 11, 21, 22, 25].map((n) => pluralForm('ru', n)), ['one', 'few', 'many', 'many', 'one', 'few', 'many']);
assert.deepEqual([1, 2, 5].map((n) => pluralForm('en', n)), ['one', 'other', 'other']);
{
  const k = 'common.tasks' as Key;
  setLang('ru');
  assert.equal(t(k, { n: 1 }), '1 задача');
  assert.equal(t(k, { n: 3 }), '3 задачи');
  assert.equal(t(k, { n: 11 }), '11 задач');
  setLang('en');
  assert.equal(t(k, { n: 1 }), '1 task');
  assert.equal(t(k, { n: 2 }), '2 tasks');
  assert.equal(tIn('ru', k, { n: 21 }), '21 задача');
  setLang('ru');
}

// ---------- кириллица в коде ----------

/**
 * Имена, по которым tree.sh не кладёт файлы в публичное дерево (`find . -iname '*имя*'`): это код только
 * приватной сборки, его тексты могут остаться русскими. В публичном снимке tree.sh нет — нет и таких файлов.
 */
function privateOnly(): RegExp | null {
  const tree = join(src, '../../../desk-rs/scripts/tree.sh');
  if (!existsSync(tree)) return null;
  const names = [...readFileSync(tree, 'utf8').matchAll(/-iname '\*(\w+)\*'/g)].map((m) => m[1]);
  return names.length ? new RegExp(names.join('|'), 'i') : null;
}
const dropped = privateOnly();

/** Файлы, где кириллица допустима: словари, тесты, private/ и код только приватной сборки. */
function exempt(rel: string): boolean {
  return (
    rel.startsWith('i18n/dict/') ||
    /\.test\.tsx?$/.test(rel) ||
    rel === 'extTests.ts' ||
    rel.startsWith('private/') ||
    (dropped?.test(rel) ?? false)
  );
}

function files(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? files(join(dir, e.name)) : /\.tsx?$/.test(e.name) ? [join(dir, e.name)] : [],
  );
}

/** Код без комментариев (строки и шаблоны остаются): номера строк сохраняются. */
function stripComments(text: string): string {
  let out = '';
  let mode: 'code' | 'line' | 'block' | "'" | '"' | '`' = 'code';
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    const next = text[i + 1];
    if (mode === 'code') {
      if (c === '/' && next === '/') mode = 'line';
      else if (c === '/' && next === '*') mode = 'block';
      else {
        if (c === "'" || c === '"' || c === '`') mode = c;
        out += c;
      }
      continue;
    }
    if (mode === 'line') {
      if (c === '\n') {
        mode = 'code';
        out += c;
      }
      continue;
    }
    if (mode === 'block') {
      if (c === '*' && next === '/') {
        mode = 'code';
        i++;
      } else if (c === '\n') out += c;
      continue;
    }
    // строка или шаблон
    out += c;
    if (c === '\\') {
      out += next ?? '';
      i++;
    } else if (c === mode) mode = 'code';
    else if (c === '\n' && mode !== '`') mode = 'code';
  }
  return out;
}

const offenders: string[] = [];
for (const file of files(src)) {
  const rel = relative(src, file).split('\\').join('/');
  if (exempt(rel)) continue;
  const raw = readFileSync(file, 'utf8').split('\n');
  stripComments(readFileSync(file, 'utf8'))
    .split('\n')
    .forEach((line, i) => {
      if (CYR.test(line) && !raw[i]?.includes('i18n-ok')) offenders.push(`${rel}:${i + 1}: ${line.trim().slice(0, 100)}`);
    });
}
assert.deepEqual(offenders, [], `кириллица вне словарей (${offenders.length}):\n${offenders.slice(0, 60).join('\n')}`);

console.log(`i18n: ${seen.size} ключей в ${Object.keys(AREAS).length} словарях, кириллицы в коде нет`);
