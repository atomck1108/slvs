// Инициатива компаньона: аватар сам заговаривает по поводу — долгая тишина при открытом окне,
// приветствие по времени суток при первом открытии, агент долго работает, задача влита, задача упала,
// владелец вернулся, факт о хозяине из записок куратора («как прошло…?», скорая дата). Ограничения: выключатель «Инициатива», не чаще раза в N минут (отметка общая для
// вкладок — localStorage), не пока владелец печатает, тишина ночью по настройке.
// Реплика уходит только аватару (облачко, эмоция, движение, голос — если владелец его включил) и в
// журнал реплик: в ленту и историю куратора не попадает и ход куратора не запускает.
// Без React и времени браузера: часы, хранилище и запрос живой реплики — снаружи (тест: companionInitiative.test.ts).

import type { CompanionSettings } from '../../../shared/types.ts';
import { lineSet, pickLine, type DayPart, type Occasion, type RecallKind } from './initiativeLines.ts';
import type { Reaction } from './reactions.ts';
import type { Emotion } from './tags.ts';

export type { Occasion, DayPart, RecallKind } from './initiativeLines.ts';

export interface InitiativeConfig {
  enabled: boolean;
  live: boolean;
  gapMinutes: number;
  silenceMinutes: number;
  workMinutes: number;
  awayMinutes: number;
  quietNight: boolean;
  nightFrom: number;
  nightTo: number;
}

export type InitiativeSettings = InitiativeConfig;

export const DEFAULT_INITIATIVE: InitiativeConfig = {
  enabled: true,
  live: false,
  gapMinutes: 20,
  silenceMinutes: 30,
  workMinutes: 25,
  awayMinutes: 15,
  quietNight: true,
  nightFrom: 23,
  nightTo: 8,
};

/** Настройки из `GET /api/companion` (старый сервер без поля — по умолчанию). */
export function initiativeConfig(s: Pick<CompanionSettings, 'initiative'> | null | undefined): InitiativeConfig {
  return { ...DEFAULT_INITIATIVE, ...(s?.initiative ?? {}) };
}

/** Последний ввод владельца моложе этого — «печатает». */
export const TYPING_MS = 10_000;
/** Черновик в поле куратора считается набором не дольше этого после последней правки. */
export const DRAFT_MS = 5 * 60_000;
/** Приветствие — только в первые минуты после открытия. */
export const GREETING_WINDOW_MS = 10 * 60_000;
/** Ключ localStorage: когда говорила (общий для вкладок) и с каким периодом суток уже здоровалась. */
export const STORE_KEY = 'desk.companion.initiative';

const MIN = 60_000;

/** Часть суток по часу (местное время). */
export function dayPart(hour: number): DayPart {
  if (hour >= 5 && hour < 12) return 'morning';
  if (hour >= 12 && hour < 17) return 'day';
  if (hour >= 17 && hour < 23) return 'evening';
  return 'night';
}

/** Период суток для приветствия: ночь после полуночи — та же ночь, что началась вечером. */
export function greetingKey(now: number, hour: number): string {
  const part = dayPart(hour);
  const day = new Date(part === 'night' && hour < 12 ? now - 12 * 3600_000 : now).toDateString();
  return `${day}:${part}`;
}

/** Ночь по настройке: `from`–`to`, через полночь или нет. */
export function isNight(hour: number, cfg: Pick<InitiativeConfig, 'nightFrom' | 'nightTo'>): boolean {
  const { nightFrom: f, nightTo: t } = cfg;
  if (f === t) return false;
  return f < t ? hour >= f && hour < t : hour >= f || hour < t;
}

export type Block = 'off' | 'night' | 'hidden' | 'typing' | 'gap';

export interface GateInput {
  now: number;
  hour: number;
  visible: boolean;
  /** Последний ввод владельца (мс) или `null`. */
  lastTyping: number | null;
  /** Черновик в поле куратора: с какого момента (последняя правка) или `null` — пусто. */
  draftSince: number | null;
  /** Когда компаньон говорил по инициативе в последний раз (любая вкладка) или `null`. */
  lastSpoke: number | null;
}

/** Почему сейчас молчать (`null` — можно говорить). */
export function blocked(cfg: InitiativeConfig, g: GateInput): Block | null {
  if (!cfg.enabled) return 'off';
  if (cfg.quietNight && isNight(g.hour, cfg)) return 'night';
  if (!g.visible) return 'hidden';
  if (g.lastTyping !== null && g.now - g.lastTyping < TYPING_MS) return 'typing';
  if (g.draftSince !== null && g.now - g.draftSince < DRAFT_MS) return 'typing';
  if (g.lastSpoke !== null && g.now - g.lastSpoke < cfg.gapMinutes * MIN) return 'gap';
  return null;
}

// ---------- вспомнить факт о хозяине ----------

/** Факт о хозяине из `GET /api/companion/memory` (записки куратора): `date` — ближайшая дата события. */
export interface OwnerFact {
  text: string;
  date: string | null;
}

/** Факт без даты вспоминается в тишине с такой вероятностью и не чаще раза в столько. */
export const RECALL_CHANCE = 0.35;
export const PLAIN_REPEAT_MS = 3 * 24 * 3600_000;
/** Отметки «уже вспоминала» старше — забываются (хранилище не растёт). */
const RECALL_KEEP_MS = 60 * 24 * 3600_000;
const DAY_MS = 24 * 3600_000;

/** Дней от сегодня (местная дата `now`) до даты `YYYY-MM-DD`; нет даты — `null`. */
export function daysUntil(date: string | null, now: number): number | null {
  const m = date ? /^(\d{4})-(\d{2})-(\d{2})$/.exec(date) : null;
  if (!m) return null;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3])).getTime();
  const t = new Date(now);
  const today = new Date(t.getFullYear(), t.getMonth(), t.getDate()).getTime();
  return Math.round((d - today) / DAY_MS);
}

/** Как вспомнить событие через `days` дней: сегодня, скоро (до 3 дней), недавно было (до недели); иначе `null`. */
export function recallKind(days: number | null): Exclude<RecallKind, 'plain'> | null {
  if (days === null) return null;
  if (days === 0) return 'today';
  if (days > 0 && days <= 3) return 'soon';
  if (days < 0 && days >= -7) return 'past';
  return null;
}

const DATE_RE = /(\d{4}-\d{2}-\d{2}|\b\d{1,2}\.\d{1,2}(?:\.\d{2,4})?\.?|\b\d{1,2}\s+(?:января|февраля|марта|апреля|мая|июня|июля|августа|сентября|октября|ноября|декабря)(?:\s+\d{4})?)/giu;

/** Суть факта для фразы: без даты и тире вокруг неё, с маленькой буквы («20.12 — Концерт» → «концерт»). */
export function factTopic(text: string): string {
  const t = text
    .replace(DATE_RE, ' ')
    .replace(/\s+/g, ' ')
    .replace(/^[\s—–\-:,.]+|[\s—–\-:,.]+$/g, '')
    .trim();
  if (!t) return text.trim();
  return t.length > 1 && t[1] === t[1].toLowerCase() ? t[0].toLowerCase() + t.slice(1) : t;
}

/** Короткий хэш для отметок (текст факта в localStorage не храним). */
export function factKey(s: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  return (h >>> 0).toString(36);
}

export interface Recall {
  fact: OwnerFact;
  kind: RecallKind;
  days: number | null;
  key: string;
}

/**
 * Какой факт вспомнить сейчас: событие сегодня, недавно прошедшее или скорое (каждое — один раз), а
 * в тишине (`plain`) — иногда факт без повода (не чаще раза в `PLAIN_REPEAT_MS`). Нечего — `null`.
 */
export function pickRecall(facts: readonly OwnerFact[], now: number, recalled: Record<string, number>, plain: boolean, random: () => number = Math.random): Recall | null {
  const dated: Recall[] = [];
  for (const fact of facts) {
    const days = daysUntil(fact.date, now);
    const kind = recallKind(days);
    if (!kind) continue;
    const key = factKey(`${kind}:${fact.date}:${fact.text}`);
    if (recalled[key] === undefined) dated.push({ fact, kind, days, key });
  }
  const rank: Record<RecallKind, number> = { today: 0, past: 1, soon: 2, plain: 3 };
  dated.sort((a, b) => rank[a.kind] - rank[b.kind] || Math.abs(a.days ?? 0) - Math.abs(b.days ?? 0));
  if (dated.length) return dated[0];
  if (!plain || !facts.length || random() >= RECALL_CHANCE) return null;
  const pool = facts
    .map((fact) => ({ fact, kind: 'plain' as const, days: daysUntil(fact.date, now), key: factKey(`plain:${fact.text}`) }))
    .filter((r) => recalled[r.key] === undefined || now - recalled[r.key] >= PLAIN_REPEAT_MS);
  if (!pool.length) return null;
  return pool[Math.floor(random() * pool.length) % pool.length];
}

/** Подробность для живой реплики: факт и когда событие. */
function recallDetail(r: Recall): string {
  const d = r.days;
  const when = d === null ? '' : d === 0 ? 'it is today' : d > 0 ? `it is in ${d} day(s)` : `it was ${-d} day(s) ago`;
  return [`fact about the owner: ${r.fact.text}`, when].filter(Boolean).join('; ');
}

/** Слова для живой реплики: часть суток. */
const PART_WORDS: Record<DayPart, string> = { morning: 'morning', day: 'afternoon', evening: 'evening', night: 'night' };

export interface LiveLine {
  text: string;
  emotion?: Emotion | null;
}

/** Реплика инициативы для аватара: `sayId` — голос (если владелец его включил) звучит в одной вкладке. */
export interface InitiativeCue extends Reaction {
  occasion: Occasion;
  say: string;
  sayId: string;
}

export interface InitiativeDeps {
  /** Хранилище отметок (localStorage; в тесте — объект). */
  store: Pick<Storage, 'getItem' | 'setItem'> | null;
  /** Час (местное время) для момента `now`. */
  hour: (now: number) => number;
  /** Живая реплика: зовётся только при `live` — `POST /api/companion/line`. */
  fetchLine: (occasion: Occasion, detail: string) => Promise<LiveLine>;
  /** Сказать: аватару (шина компаньона) и в журнал реплик. */
  emit: (cue: InitiativeCue) => void;
  random?: () => number;
}

interface Stored {
  last?: number;
  greeted?: string;
  /** Отметки вспомненных фактов: хэш → когда. */
  recalled?: Record<string, number>;
}

/** Повод, его подробность (номер задачи) и эмоция/движение реакции доски, если есть. */
interface Pending {
  occasion: Occasion;
  task: string;
  emotion?: Emotion;
  motion?: string;
  /** Повод `remember`: какой факт и как. */
  recall?: Recall;
}

/**
 * Движок инициативы одной вкладки. Время — параметром (`now`), без таймеров: хук `useInitiative`
 * зовёт `tick` по таймеру и передаёт события (ввод, видимость, доска).
 */
export class Initiative {
  cfg: InitiativeConfig = { ...DEFAULT_INITIATIVE };
  /** Факты о хозяине (записки куратора проекта); пусто — вспоминать нечего. */
  facts: OwnerFact[] = [];
  private started: number;
  private activity: number;
  private lastTyping: number | null = null;
  private draftSince: number | null = null;
  private visible = true;
  private hiddenSince: number | null = null;
  /** Работающие задачи: с какого момента и подпись. */
  private working = new Map<string, { since: number; label: string }>();
  /** О каких задачах уже сказала «долго работает». */
  private workSaid = new Set<string>();
  private lastText: string | null = null;
  private seq = 0;

  constructor(
    private deps: InitiativeDeps,
    now: number,
  ) {
    this.started = now;
    this.activity = now;
  }

  private read(): Stored {
    try {
      const raw = this.deps.store?.getItem(STORE_KEY);
      const v = raw ? (JSON.parse(raw) as unknown) : null;
      return v && typeof v === 'object' ? (v as Stored) : {};
    } catch {
      return {};
    }
  }

  private write(patch: Stored) {
    try {
      this.deps.store?.setItem(STORE_KEY, JSON.stringify({ ...this.read(), ...patch }));
    } catch {
      // приватный режим — лимит действует только в этой вкладке
    }
  }

  /** Почему сейчас молчать (`null` — можно). */
  block(now: number): Block | null {
    const last = this.read().last;
    return blocked(this.cfg, {
      now,
      hour: this.deps.hour(now),
      visible: this.visible,
      lastTyping: this.lastTyping,
      draftSince: this.draftSince,
      lastSpoke: typeof last === 'number' ? last : null,
    });
  }

  /** Владелец печатает (любое поле страницы). */
  typing(now: number) {
    this.lastTyping = now;
    this.activity = now;
  }

  /** Черновик в поле куратора: появился (`true`) или пусто. */
  draft(has: boolean, now: number) {
    this.draftSince = has ? now : null;
    this.activity = now;
  }

  /** Владелец что-то сделал (отправил сообщение, кликнул): тишина начинается заново. */
  touch(now: number) {
    this.activity = now;
  }

  /** Окно скрыто или снова видно; вернулся после долгого отсутствия — повод. */
  visibility(visible: boolean, now: number): Promise<boolean> {
    const was = this.visible;
    this.visible = visible;
    if (!visible) {
      if (was) this.hiddenSince = now;
      return Promise.resolve(false);
    }
    const away = this.hiddenSince !== null ? now - this.hiddenSince : 0;
    this.hiddenSince = null;
    this.activity = now;
    if (was || away < this.cfg.awayMinutes * MIN) return Promise.resolve(false);
    return this.say({ occasion: 'return', task: '' }, now);
  }

  /** Работающие задачи из списка чатов (уже работали к открытию — отсчёт с `now`). */
  setWorking(tasks: readonly { id: string; working: boolean; label?: string }[] | undefined, now: number) {
    const ids = new Set<string>();
    for (const t of tasks ?? []) {
      if (!t.working) continue;
      ids.add(t.id);
      if (!this.working.has(t.id)) this.working.set(t.id, { since: now, label: t.label ?? '' });
    }
    for (const id of [...this.working.keys()]) if (!ids.has(id)) this.working.delete(id);
  }

  /** Пульс доски: агент взялся (`working`), остановился, задача влита (`done`) или упала (`failed`). */
  pulse(task: string, kind: 'working' | 'idle' | 'done' | 'failed', label: string, now: number) {
    if (kind === 'working') {
      if (!this.working.has(task)) this.working.set(task, { since: now, label });
      return;
    }
    this.working.delete(task);
    this.workSaid.delete(task);
  }

  /**
   * Реплика на влитую или упавшую задачу. `true` — инициатива скажет сама (облачко реакции доски
   * не нужно); `false` — молчит (выключена, ночь, набор текста, лимит): реакция доски как раньше.
   */
  board(occasion: 'done' | 'failed', label: string, cue: { emotion?: Emotion; motion?: string }, now: number): boolean {
    if (this.block(now)) return false;
    void this.say({ occasion, task: label, ...cue }, now);
    return true;
  }

  /** Проверка по таймеру: приветствие, долгая работа агента, тишина. `true` — заговорила. */
  tick(now: number): Promise<boolean> {
    if (this.block(now)) return Promise.resolve(false);
    const key = greetingKey(now, this.deps.hour(now));
    if (now - this.started < GREETING_WINDOW_MS && this.read().greeted !== key) {
      this.write({ greeted: key });
      return this.say({ occasion: 'greeting', task: '' }, now);
    }
    const due = this.recall(now, false);
    if (due) return this.say({ occasion: 'remember', task: factTopic(due.fact.text), recall: due }, now);
    for (const [id, w] of this.working) {
      if (!this.workSaid.has(id) && now - w.since >= this.cfg.workMinutes * MIN) {
        this.workSaid.add(id);
        return this.say({ occasion: 'work', task: w.label }, now);
      }
    }
    if (now - this.activity >= this.cfg.silenceMinutes * MIN) {
      this.activity = now;
      const r = this.recall(now, true);
      if (r) return this.say({ occasion: 'remember', task: factTopic(r.fact.text), recall: r }, now);
      return this.say({ occasion: 'silence', task: '' }, now);
    }
    return Promise.resolve(false);
  }

  /** Факт, который пора вспомнить (с отметкой, чтобы не повторяться); `plain` — и без даты, иногда. */
  private recall(now: number, plain: boolean): Recall | null {
    if (!this.facts.length) return null;
    const old = this.read().recalled ?? {};
    const r = pickRecall(this.facts, now, old, plain, this.deps.random);
    if (!r) return null;
    const recalled: Record<string, number> = {};
    for (const [k, t] of Object.entries(old)) if (typeof t === 'number' && now - t < RECALL_KEEP_MS) recalled[k] = t;
    recalled[r.key] = now;
    this.write({ recalled });
    return r;
  }

  /** Сказать: отметка лимита сразу (другие вкладки промолчат), фраза — локальная или живая. */
  private async say(p: Pending, now: number): Promise<boolean> {
    if (this.block(now)) return false;
    this.write({ last: now });
    const part = dayPart(this.deps.hour(now));
    const set = lineSet(p.occasion, part, p.recall?.kind);
    const local = pickLine(set, p.task, this.lastText, this.deps.random);
    let text = local.text;
    let emotion: Emotion | undefined = p.emotion ?? set.emotion;
    if (this.cfg.live) {
      const detail = p.recall
        ? recallDetail(p.recall)
        : [p.occasion === 'greeting' || p.occasion === 'silence' ? `time of day: ${PART_WORDS[part]}` : '', p.task ? `task: ${p.task}` : ''].filter(Boolean).join('; ');
      try {
        const live = await this.deps.fetchLine(p.occasion, detail);
        if (live.text.trim()) {
          text = live.text.trim();
          if (live.emotion) emotion = live.emotion;
        }
      } catch {
        // модель недоступна — локальная фраза
      }
      // Пока ждали модель, владелец начал печатать — промолчать.
      if (this.cfg.enabled === false || (this.lastTyping !== null && this.lastTyping > now)) return false;
    }
    this.lastText = text;
    this.seq += 1;
    this.deps.emit({ occasion: p.occasion, emotion, motion: p.motion ?? local.motion, say: text, sayId: `init:${now}:${this.seq}` });
    return true;
  }
}
