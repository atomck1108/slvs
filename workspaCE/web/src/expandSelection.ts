// Ctrl+W — расширить выделение, Ctrl+Shift+W — сузить обратно (как Extend Selection в WebStorm).
// Шаги: слово → токен-путь (`a/b.c`) → токен без пробелов → строка в кавычках (без и с кавычками) →
// содержимое скобок → скобки целиком → строка (без отступа, целиком) → абзац → весь текст.

export type Range = [number, number];

const WORD = /[\p{L}\p{N}_]/u;
const PATHISH = /[\p{L}\p{N}_./\\\-~:@#]/u;
const OPEN = '([{';
const CLOSE = ')]}';
const QUOTES = '"\'`«»';

function grow(text: string, s: number, e: number, re: RegExp): Range {
  let a = s;
  let b = e;
  while (a > 0 && re.test(text[a - 1])) a--;
  while (b < text.length && re.test(text[b])) b++;
  return [a, b];
}

/** Слово или токен вокруг выделения: выделение должно целиком лежать в нём. */
function runAround(text: string, s: number, e: number, re: RegExp): Range | null {
  for (let i = s; i < e; i++) if (!re.test(text[i])) return null;
  if (s === e && !(s < text.length && re.test(text[s])) && !(s > 0 && re.test(text[s - 1]))) return null;
  const r = grow(text, s, e, re);
  return r[1] > r[0] ? r : null;
}

function lineBounds(text: string, s: number, e: number): Range {
  const a = text.lastIndexOf('\n', s - 1) + 1;
  let b = text.indexOf('\n', e > s && text[e - 1] === '\n' ? e - 1 : e);
  if (b < 0) b = text.length;
  return [a, Math.max(a, b)];
}

/** Пары кавычек в строке: внутри кавычки другие кавычки не считаются, `\` экранирует. */
function quotePairs(text: string, from: number, to: number): Range[] {
  const out: Range[] = [];
  let open = -1;
  let closer = '';
  for (let i = from; i < to; i++) {
    const c = text[i];
    if (c === '\\') {
      i++;
      continue;
    }
    if (open < 0) {
      const k = QUOTES.indexOf(c);
      if (k < 0 || c === '»') continue;
      open = i;
      closer = c === '«' ? '»' : c;
    } else if (c === closer) {
      out.push([open, i]);
      open = -1;
    }
  }
  return out;
}

/** Ближайшие скобки вокруг выделения: [открывающая, закрывающая]. */
function bracketsAround(text: string, s: number, e: number): Range | null {
  const stack: number[] = [];
  let left = -1;
  for (let i = s - 1; i >= 0; i--) {
    const c = text[i];
    if (CLOSE.includes(c)) stack.push(CLOSE.indexOf(c));
    else if (OPEN.includes(c)) {
      const k = OPEN.indexOf(c);
      if (stack.length === 0) {
        left = i;
        break;
      }
      if (stack[stack.length - 1] === k) stack.pop();
    }
  }
  if (left < 0) return null;
  const want = OPEN.indexOf(text[left]);
  let depth = 0;
  for (let i = e; i < text.length; i++) {
    const c = text[i];
    if (OPEN[want] === c) depth++;
    else if (CLOSE[want] === c) {
      if (depth === 0) return [left, i];
      depth--;
    }
  }
  return null;
}

function paragraph(text: string, s: number, e: number): Range {
  const blank = /\n[ \t]*\n/g;
  let a = 0;
  let b = text.length;
  for (const m of text.matchAll(blank)) {
    const ms = m.index ?? 0;
    const me = ms + m[0].length;
    if (me <= s) a = me;
    else if (ms >= e) {
      b = ms;
      break;
    }
  }
  return [a, b];
}

function candidates(text: string, s: number, e: number): Range[] {
  const out: Range[] = [];
  const push = (r: Range | null) => {
    if (r) out.push(r);
  };
  const [ls, le] = lineBounds(text, s, e);
  // Содержимое кавычек и скобок вокруг выделения: токены не вылезают за него.
  const inner: Range[] = [];
  for (const [qa, qb] of quotePairs(text, ls, le)) {
    if (qa < s && qb >= e) inner.push([qa + 1, qb]);
    if (qa <= s && qb + 1 >= e) out.push([qa, qb + 1]);
  }
  // Скобки: содержимое, затем скобки целиком; внешние уровни — на следующих нажатиях.
  let br = bracketsAround(text, s, e);
  if (!br && s < text.length && OPEN.includes(text[s]) && e === s) br = bracketsAround(text, s + 1, s + 1);
  if (br) {
    inner.push([br[0] + 1, br[1]]);
    out.push([br[0], br[1] + 1]);
  } else if (s > 0 && e < text.length && OPEN.includes(text[s - 1]) && CLOSE.includes(text[e])) {
    out.push([s - 1, e + 1]);
  }
  out.push(...inner);
  const clip = inner.reduce<Range>((c, r) => (r[0] >= c[0] && r[1] <= c[1] ? r : c), [0, text.length]);
  const clipped = (r: Range | null): Range | null => {
    if (!r) return null;
    let [a, b] = [Math.max(r[0], clip[0]), Math.min(r[1], clip[1])];
    while (b > e && /[,;]/.test(text[b - 1])) b--;
    return b > a ? [a, b] : null;
  };
  push(runAround(text, s, e, WORD));
  push(clipped(runAround(text, s, e, PATHISH)));
  push(clipped(runAround(text, s, e, /\S/u)));
  const line = text.slice(ls, le);
  const indent = line.length - line.trimStart().length;
  const tail = line.length - line.trimEnd().length;
  out.push([ls + indent, le - tail]);
  out.push([ls, le]);
  out.push(paragraph(text, s, e));
  out.push([0, text.length]);
  return out;
}

/** Следующий шаг расширения: наименьший диапазон, который строго шире [start, end]. */
export function expandSelection(text: string, start: number, end: number): Range {
  const s = Math.max(0, Math.min(start, end));
  const e = Math.min(text.length, Math.max(start, end));
  let best: Range | null = null;
  for (const [a, b] of candidates(text, s, e)) {
    if (a > s || b < e || b - a <= e - s) continue;
    if (!best || b - a < best[1] - best[0]) best = [a, b];
  }
  return best ?? [s, e];
}

type Field = HTMLTextAreaElement | HTMLInputElement;
interface Stack {
  value: string;
  current: Range;
  prev: Range[];
}
const stacks = new WeakMap<Field, Stack>();

function isTextField(el: EventTarget | null): el is Field {
  if (el instanceof HTMLTextAreaElement) return true;
  return el instanceof HTMLInputElement && ['text', 'search', ''].includes(el.type);
}

/** Шаг Ctrl+W / Ctrl+Shift+W для поля; стек сбрасывается, если текст или выделение поменялись не нами. */
export function stepSelection(el: Field, shrink: boolean): void {
  const s = el.selectionStart ?? 0;
  const e = el.selectionEnd ?? s;
  let st = stacks.get(el);
  if (!st || st.value !== el.value || st.current[0] !== s || st.current[1] !== e) {
    st = { value: el.value, current: [s, e], prev: [] };
    stacks.set(el, st);
  }
  let next: Range;
  if (shrink) {
    const p = st.prev.pop();
    if (!p) return;
    next = p;
  } else {
    next = expandSelection(el.value, s, e);
    if (next[0] === s && next[1] === e) return;
    st.prev.push([s, e]);
  }
  st.current = next;
  el.setSelectionRange(next[0], next[1]);
}

/** Один обработчик на всё приложение: Ctrl+W никогда не закрывает окно, в текстовых полях — выделение. */
export function installExpandSelection(target: Window = window): void {
  target.addEventListener(
    'keydown',
    (ev) => {
      if (!ev.ctrlKey || ev.altKey || ev.metaKey || ev.code !== 'KeyW') return;
      ev.preventDefault();
      if (isTextField(ev.target)) {
        ev.stopPropagation();
        stepSelection(ev.target, ev.shiftKey);
      }
    },
    true,
  );
}
