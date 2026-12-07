// Производительность ввода в WebKitGTK (Tauri на Linux без DMA-BUF): каждый кадр — перерисовка всего
// окна, и размытые тени, фильтры и бесконечные плавные анимации превращают каждую нажатую клавишу
// в долгий кадр (символы «приходят с опозданием», Backspace стирает лишнее после отпускания).
// Правила для своего CSS: тени без размытия, без filter/backdrop-filter с blur, бесконечные
// анимации — только steps() с шагом ровно ECONOMY_STEP_MS (10 кадров/с, задержки — на той же сетке) и только с именем
// из anim.ts (там общая фаза и пауза вне экрана и в скрытом окне), без will-change. Анимируются и переходят только transform и opacity (не width, top,
// margin, box-shadow, filter, цвет…). См. README «Производительность ввода» и «Анимации».
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ECONOMY_STEP_MS, INFINITE_ANIMATIONS } from './anim.ts';

const root = dirname(fileURLToPath(import.meta.url));

function cssFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? cssFiles(join(dir, e.name)) : e.name.endsWith('.css') ? [join(dir, e.name)] : [],
  );
}

/** Разбить список теней по запятым верхнего уровня (не внутри rgb(…)). */
function splitTop(value: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let cur = '';
  for (const ch of value) {
    if (ch === '(') depth++;
    if (ch === ')') depth--;
    if (ch === ',' && depth === 0) {
      out.push(cur);
      cur = '';
    } else cur += ch;
  }
  out.push(cur);
  return out.map((s) => s.trim()).filter(Boolean);
}

/** Радиус размытия тени: третья длина (после смещений x и y); нет — 0. */
function blurOf(shadow: string): number {
  const lengths = shadow
    .replace(/\b(rgba?|hsla?|color-mix|var)\([^)]*\)/g, ' ')
    .split(/\s+/)
    .filter((t) => /^-?\d*\.?\d+(px|rem|em)?$/.test(t));
  return lengths.length >= 3 ? parseFloat(lengths[2]) : 0;
}

/** Что можно анимировать и переводить: композитинг без раскладки и перерисовки. */
const MOTION_OK = new Set(['transform', 'opacity', 'translate', 'rotate', 'scale']);

export function cssProblems(css: string): string[] {
  const problems: string[] = [];
  const text = css.replace(/\/\*[\s\S]*?\*\//g, '');
  // Значения переменных (--shadow…) тоже проверяем как тени.
  const decl = /(--[\w-]*shadow[\w-]*|box-shadow|text-shadow)\s*:\s*([^;{}]+);/g;
  for (const m of text.matchAll(decl)) {
    for (const s of splitTop(m[2])) if (blurOf(s) > 0) problems.push(`${m[1]}: размытие в «${s}»`);
  }
  for (const m of text.matchAll(/(backdrop-filter|(?<![\w-])filter)\s*:\s*([^;{}]+);/g)) {
    if (m[1] === 'backdrop-filter' || /blur\(|drop-shadow\(/.test(m[2])) problems.push(`${m[1]}: ${m[2].trim()}`);
  }
  for (const m of text.matchAll(/will-change\s*:\s*([^;{}]+);/g)) problems.push(`will-change: ${m[1].trim()}`);
  // Плавная бесконечная анимация — только в плавном режиме (`:root[data-motion='smooth']`, motion.ts:
  // окно рисует через GPU); в экономном — шагами steps().
  for (const r of text.matchAll(/([^{};]*)\{([^{}]*)\}/g)) {
    if (/\[data-motion=['"]?smooth['"]?\]/.test(r[1])) continue;
    for (const m of r[2].matchAll(/animation\s*:\s*([^;{}]+);/g)) {
      const v = m[1];
      if (/\binfinite\b/.test(v) && !/steps\(/.test(v)) problems.push(`бесконечная плавная анимация: ${v.trim()}`);
    }
  }
  // @keyframes — только transform и opacity: остальное (width, top, margin, тени, фильтры, фон) — раскладка
  // или перерисовка на каждом кадре.
  for (const m of text.matchAll(/@keyframes\s+([\w-]+)\s*\{((?:[^{}]*\{[^{}]*\})*)[^{}]*\}/g)) {
    for (const p of m[2].matchAll(/([\w-]+)\s*:/g))
      if (!MOTION_OK.has(p[1])) problems.push(`@keyframes ${m[1]}: анимируется ${p[1]}`);
  }
  for (const m of text.matchAll(/(?<![\w-])transition(-property)?\s*:\s*([^;{}]+);/g)) {
    for (const item of splitTop(m[2])) {
      const prop = item.split(/\s+/)[0];
      if (prop !== 'none' && !MOTION_OK.has(prop) && prop !== 'visibility') problems.push(`transition: ${prop}`);
    }
  }
  for (const m of text.matchAll(/(?<![\w-])animation\s*:\s*([^;{}]+);/g)) {
    const v = m[1];
    if (/\binfinite\b/.test(v) && !v.split(/[\s,]+/).some((t) => (INFINITE_ANIMATIONS as readonly string[]).includes(t)))
      problems.push(`бесконечная анимация без паузы вне экрана (имя не из anim.ts): ${v.trim()}`);
  }
  // Переключаемый атрибут/класс на корне со «всем потомкам» (`:root[data-x] *`, `html.typing *`):
  // каждое переключение — пересчёт стилей всего документа (в WebKitGTK на слабом процессоре ~40 мс).
  for (const m of text.matchAll(/(?:^|[},])\s*((?::root|html)(?:\[[^\]]*\]|\.[\w-]+|:[\w-]+(?:\([^)]*\))?)+\s+\*[^,{]*)/g))
    problems.push(`селектор на весь документ: ${m[1].trim()}`);
  return problems;
}

/** Точки @keyframes (доли 0…1, вместе с неявными 0 и 1): steps() в `animation` действует на каждый отрезок между ними. */
function keyframeStops(css: string): Map<string, number[]> {
  const out = new Map<string, number[]>();
  for (const m of css.matchAll(/@keyframes\s+([\w-]+)\s*\{((?:[^{}]*\{[^{}]*\})*)[^{}]*\}/g)) {
    const stops = new Set([0, 1]);
    for (const b of m[2].matchAll(/([^{}]*)\{/g))
      for (const sel of b[1].split(',').map((x) => x.trim()))
        stops.add(sel === 'from' ? 0 : sel === 'to' ? 1 : parseFloat(sel) / 100);
    out.set(m[1], [...stops].sort((a, b) => a - b));
  }
  return out;
}

const ms = (t: string) => parseFloat(t) * (t.endsWith('ms') ? 1 : 1000);
const onGrid = (v: number) => Math.abs(v / ECONOMY_STEP_MS - Math.round(v / ECONOMY_STEP_MS)) < 1e-6;

/**
 * Бесконечные анимации экономного режима на общей сетке (anim.ts): каждый шаг каждого отрезка @keyframes —
 * ровно ECONOMY_STEP_MS, задержки кратны ему. Тогда шаги всех спиннеров и точек совпадают (одна перерисовка окна
 * на шаг) и идут 1000 / ECONOMY_STEP_MS кадров в секунду — не чаще (ввод) и не реже (рывки). `css` — весь CSS
 * панели: @keyframes и правила с ними лежат в разных файлах.
 */
export function stepProblems(css: string): string[] {
  const problems: string[] = [];
  const text = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const stops = keyframeStops(text);
  for (const r of text.matchAll(/([^{};]*)\{([^{}]*)\}/g)) {
    if (/\[data-motion=['"]?smooth['"]?\]/.test(r[1])) continue;
    for (const m of r[2].matchAll(/(?<![\w-])animation\s*:\s*([^;{}]+);/g)) {
      for (const one of splitTop(m[1])) {
        const steps = /steps\(\s*(\d+)/.exec(one);
        if (!/\binfinite\b/.test(one) || !steps) continue;
        const tokens = one.split(/\s+/);
        const [dur, delay] = tokens.filter((t) => /^\d*\.?\d+m?s$/.test(t)).map(ms);
        const name = tokens.find((t) => stops.has(t));
        if (!name || dur === undefined) {
          problems.push(`${one}: не найдены @keyframes или длительность`);
          continue;
        }
        const st = stops.get(name)!;
        for (let i = 1; i < st.length; i++) {
          const step = (dur * (st[i] - st[i - 1])) / Number(steps[1]);
          if (Math.abs(step - ECONOMY_STEP_MS) > 1e-6) problems.push(`${one}: шаг ${+step.toFixed(1)} мс, нужно ${ECONOMY_STEP_MS}`);
        }
        if (delay !== undefined && !onGrid(delay)) problems.push(`${one}: задержка ${delay} мс не на сетке ${ECONOMY_STEP_MS} мс`);
      }
    }
    for (const m of r[2].matchAll(/animation-delay\s*:\s*([^;{}]+);/g))
      for (const d of splitTop(m[1])) if (!onGrid(ms(d))) problems.push(`animation-delay: ${d} не на сетке ${ECONOMY_STEP_MS} мс`);
  }
  return problems;
}

// Правило сетки на примерах: прежние 2 кадра/с и смена раз в секунду не проходят, 10 кадров/с — проходят.
const kf = '@keyframes spin { to { transform: rotate(360deg); } } @keyframes pulse { 50% { opacity: 0.3; } }';
assert.deepEqual(stepProblems(`${kf} .a { animation: spin 1.2s steps(12) infinite; } .b { animation: pulse 2s steps(10) infinite; }`), []);
assert.deepEqual(stepProblems(`${kf} .c { animation: pulse 1.2s steps(6) infinite; } .c:nth-child(2) { animation-delay: 0.2s; }`), []);
assert.equal(stepProblems(`${kf} .a { animation: spin 2s steps(4) infinite; }`).length, 1);
assert.equal(stepProblems(`${kf} .b { animation: pulse 2s steps(1) infinite; }`).length, 2);
assert.equal(stepProblems(`${kf} .c { animation: pulse 1.2s steps(6) 0.15s infinite; }`).length, 1);
assert.equal(stepProblems(`${kf} .c i { animation-delay: 0.15s; }`).length, 1);
assert.deepEqual(stepProblems(`${kf} :root[data-motion='smooth'] .a { animation: spin 0.9s linear infinite; }`), []);

// Наш CSS.
const files = cssFiles(root);
assert.ok(files.length > 0);
const found = files.flatMap((f) => cssProblems(readFileSync(f, 'utf8')).map((p) => `${f.slice(root.length + 1)}: ${p}`));
assert.deepEqual(found, [], `CSS, дорогой для WebKitGTK:\n${found.join('\n')}`);
const steps = stepProblems(files.map((f) => readFileSync(f, 'utf8')).join('\n'));
assert.deepEqual(steps, [], `Бесконечные анимации не на общей сетке ${ECONOMY_STEP_MS} мс (anim.ts):\n${steps.join('\n')}`);
// «Уменьшить движение» в системе выключает анимации и переходы.
// styles.css — только @import файлов областей (styles/*.css); читаем их в том же порядке.
const appCss = [...readFileSync(join(root, 'styles.css'), 'utf8').matchAll(/@import '([^']+)';/g)]
  .map((m) => readFileSync(join(root, m[1]), 'utf8'))
  .join('');
assert.match(appCss, /@media \(prefers-reduced-motion: reduce\)\s*\{[^}]*animation: none !important;\s*transition: none !important;/);

console.log('cssPerf ok');
