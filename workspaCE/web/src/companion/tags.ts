// Теги компаньона в ответе куратора: `[happy]`, `[motion:wave]`, `[turn:back]`, `[say: реплика]`, `[outfit:sakura]`,
// `[bg:night]`, `[affection:+2]` — в начале строки (после маркера списка или цитаты) или в её конце. Панель
// вырезает их из видимого текста; эмоции и движения отдаёт аватару, а наряд, фон и симпатию
// применяет сервер (`companion/reply.rs`, то же правило). Чистые функции (тест: companion.test.ts),
// без three.js — живут в основном чанке.

export const EMOTIONS = ['neutral', 'happy', 'angry', 'sad', 'relaxed', 'surprised'] as const;
export type Emotion = (typeof EMOTIONS)[number];

/** Один набор тегов строки: эмоция, движение, реплика аватара (наряд, фон и симпатию применяет сервер). */
export interface Cue {
  emotion?: Emotion;
  motion?: string;
  /** Поворот всем телом `[turn:front|back|left|right|<градусы>]` (`facing.ts` → `turnAngle`). */
  turn?: string;
  /** Реплика аватара `[say: …]`: облачко над ним и журнал реплик, в ленте её нет. */
  say?: string;
}

/** Самая длинная реплика аватара в теге. */
export const SAY_MAX = 400;

const NAME = '[a-z0-9_-]{1,40}';
const TAG_BODY = `(neutral|happy|angry|sad|relaxed|surprised|motion:${NAME}|turn:${NAME}|outfit:${NAME}|bg:${NAME}|affection:[+-]?\\d{1,3}|say:[^\\[\\]\\n]{1,${SAY_MAX}})`;
const TAG = new RegExp(`^\\[${TAG_BODY}\\][ \\t]*`, 'i');
const TAIL = new RegExp(`[ \\t]*\\[${TAG_BODY}\\][ \\t]*$`, 'i');
/** Недопечатанный тег в конце потока: `[hap`, `[motion:wa`, `[affection:+`. */
const PARTIAL = /^\[(?:[a-z]{0,9}|(?:motion|turn|outfit|bg):[a-z0-9_-]{0,40}|affection:[+-]?\d{0,3}|say:[^[\]\n]{0,400})$/i;
const PARTIAL_TAIL = /[ \t]*\[(?:[a-z]{1,9}|(?:motion|turn|outfit|bg):[a-z0-9_-]{0,40}|affection:[+-]?\d{0,3}|say:[^[\]\n]{0,400})$/i;

function isEmotion(s: string): s is Emotion {
  return (EMOTIONS as readonly string[]).includes(s);
}

/**
 * Вырезать теги из начала строк (вне блоков кода) и собрать их по порядку. `streaming` — текст ещё
 * печатается: недописанный тег в начале последней строки тоже прячется.
 */
export function parseCues(text: string, streaming = false): { text: string; cues: Cue[] } {
  if (!text.includes('[')) return { text, cues: [] };
  const lines = text.split('\n');
  const cues: Cue[] = [];
  let fence = false;
  let changed = false;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*(```|~~~)/.test(line)) {
      fence = !fence;
      continue;
    }
    if (fence) continue;
    const lead = /^[ \t]*(?:[-*+>][ \t]+|\d+[.)][ \t]+)?/.exec(line)?.[0] ?? '';
    let rest = line.slice(lead.length);
    const cue: Cue = {};
    let found = false;
    const take = (raw: string) => {
      const tag = raw.toLowerCase();
      if (tag.startsWith('say:')) {
        const said = raw.slice(4).trim();
        if (said) cue.say = cue.say ? `${cue.say} ${said}` : said;
      } else if (tag.startsWith('motion:')) cue.motion ??= tag.slice(7);
      else if (tag.startsWith('turn:')) cue.turn ??= tag.slice(5);
      else if (isEmotion(tag)) cue.emotion ??= tag;
      found = true;
    };
    for (let m = TAG.exec(rest); m; m = TAG.exec(rest)) {
      take(m[1]);
      rest = rest.slice(m[0].length);
    }
    for (let m = TAIL.exec(rest); m; m = TAIL.exec(rest)) {
      take(m[1]);
      rest = rest.slice(0, rest.length - m[0].length);
    }
    if (streaming && i === lines.length - 1) {
      if (PARTIAL.test(rest)) {
        rest = '';
        found = true;
      } else {
        const p = PARTIAL_TAIL.exec(rest);
        if (p) {
          rest = rest.slice(0, p.index);
          found = true;
        }
      }
    }
    if (found) {
      changed = true;
      lines[i] = lead + rest;
      if (cue.emotion || cue.motion || cue.turn || cue.say) cues.push(cue);
    }
  }
  return { text: changed ? lines.join('\n') : text, cues };
}

/** Только видимый текст (лента). */
export function stripCues(text: string, streaming = false): string {
  return parseCues(text, streaming).text;
}

/** Сколько держать облачко реплики, мс: по длине фразы, 3–14 с. */
export function sayMs(text: string): number {
  return Math.min(14000, 3000 + [...text].length * 60);
}

/** Время записи журнала: «14:05», не сегодня — «03.12 14:05». */
export function sayTime(ts: string, now: Date = new Date()): string {
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return '';
  const two = (n: number) => String(n).padStart(2, '0');
  const hm = `${two(d.getHours())}:${two(d.getMinutes())}`;
  return d.toDateString() === now.toDateString() ? hm : `${two(d.getDate())}.${two(d.getMonth() + 1)} ${hm}`;
}

/** Реплики аватара из готового ответа, по порядку. */
export function sayLines(text: string): string[] {
  if (!/\[say:/i.test(text)) return [];
  return parseCues(text).cues.flatMap((c) => (c.say ? [c.say] : []));
}

/** Запись журнала реплик аватара: id ответа + номер реплики в нём. */
export interface SayEntry {
  id: string;
  ts: string;
  text: string;
}

/** Реплики аватара из ответов куратора (лента): старые сверху, новые снизу. */
export function sayLog(items: readonly { kind: string; id?: string; ts?: string; text?: string | null; streaming?: boolean }[]): SayEntry[] {
  const out: SayEntry[] = [];
  for (const it of items) {
    if (it.kind !== 'assistant' || it.streaming || !it.text || !it.id) continue;
    sayLines(it.text).forEach((text, i) => out.push({ id: `${it.id}:${i}`, ts: it.ts ?? '', text }));
  }
  return out;
}

/** Слить журнал: прежние записи + новые без повторов (по id), не больше `cap` последних. */
export function mergeSayLog(prev: readonly SayEntry[], next: readonly SayEntry[], cap = 300): SayEntry[] {
  const seen = new Set(prev.map((e) => e.id));
  const out = [...prev, ...next.filter((e) => !seen.has(e.id))];
  return out.length > cap ? out.slice(out.length - cap) : out;
}

/** Виземы VRM для заглушки речи по тексту: гласная → рот (aa/ih/ou/ee/oh), остальное — закрыт. */
export type Viseme = 'aa' | 'ih' | 'ou' | 'ee' | 'oh';
const VOWELS: Record<string, Viseme> = {
  а: 'aa', я: 'aa', a: 'aa',
  и: 'ih', ы: 'ih', i: 'ih', y: 'ih',
  у: 'ou', ю: 'ou', u: 'ou', w: 'ou',
  е: 'ee', э: 'ee', e: 'ee',
  о: 'oh', ё: 'oh', o: 'oh',
};

/** Последовательность визем по буквам: `null` — пауза (согласная, пробел). */
export function visemes(text: string): (Viseme | null)[] {
  return [...stripCues(text).toLowerCase()].filter((c) => /[\p{L}\s.,!?]/u.test(c)).map((c) => VOWELS[c] ?? null);
}
