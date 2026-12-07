// Живые фразы на касания: фразу пишет быстрая дешёвая модель (`POST /api/companion/touch/line`,
// та же модель, что у мини-чата). Анимация и эмоция касания играют сразу, фраза ждёт модель не дольше
// `TOUCH_LIVE_TIMEOUT_MS`; не успела, ошибка, живые реплики выключены, запрос уже идёт или с прошлого
// запроса прошло меньше `TOUCH_LIVE_GAP_MS` — локальная фраза из `touchLines.ts`. Тест:
// companionTouchLive.test.ts.
//
// Удачные живые фразы сервер копит (`GET /api/companion/touch/lines`); вместо локальной фразы звучит
// случайная из них или заготовка (`pick`), кроме недавно сказанных в том же месте.

import type { Gesture, TouchKind, TouchZone } from './touch.ts';
import type { Emotion } from './tags.ts';

/** Не чаще одного запроса за столько мс; промежуточные касания — локальные фразы. */
export const TOUCH_LIVE_GAP_MS = 2500;
/** Дольше фразу не ждём (сервер сам сдаётся раньше — через 3,5 с). */
export const TOUCH_LIVE_TIMEOUT_MS = 4000;

/** Сколько последних фраз одного места (ключ касания и симпатия) не повторять. */
export const TOUCH_RECENT = 6;

/** Сохранённая живая фраза (`GET /api/companion/touch/lines`). */
export interface SavedLine {
  key: string;
  warm: boolean;
  text: string;
  emotion?: Emotion | null;
}

export interface TouchAsk {
  zone: TouchZone;
  gesture: Gesture;
  kind: TouchKind;
  emotion?: Emotion;
}

export interface TouchLine {
  text: string;
  emotion?: Emotion | null;
  model?: string;
  /** `pool` — выбрана из запаса сервера (decision-модуль), `live` — сгенерирована сейчас. */
  from?: 'pool' | 'live';
}

/**
 * Итог запроса: `line` — фраза модели; `local` — сказать локальную (не успела или ошибка);
 * `stale` — пока ждали, было новое касание: оно уже сказало своё, эту фразу не говорить.
 */
export type TouchLiveResult = { line: TouchLine } | 'local' | 'stale';

export class TouchLive {
  /** Живые реплики включены (настройки компаньона). */
  enabled = false;
  private lastAt = Number.NEGATIVE_INFINITY;
  private busy = false;
  private gen = 0;
  private saved = new Map<string, string[]>();
  private recent = new Map<string, string[]>();

  constructor(
    private fetchLine: (a: TouchAsk) => Promise<TouchLine>,
    private gapMs = TOUCH_LIVE_GAP_MS,
    private timeoutMs = TOUCH_LIVE_TIMEOUT_MS,
  ) {}

  /**
   * Касание в момент `now`: `null` — сразу локальная фраза (без запроса); иначе промис итога.
   * Каждое касание сбрасывает ожидание прошлого: его фраза придёт как `stale`.
   */
  ask(a: TouchAsk, now: number): Promise<TouchLiveResult> | null {
    const my = ++this.gen;
    if (!this.enabled || this.busy || now - this.lastAt < this.gapMs) return null;
    this.lastAt = now;
    this.busy = true;
    return new Promise<TouchLiveResult>((resolve) => {
      let over = false;
      const done = (line: TouchLine | null) => {
        if (over) return;
        over = true;
        clearTimeout(timer);
        this.busy = false;
        if (my !== this.gen) resolve('stale');
        else resolve(line ? { line } : 'local');
      };
      const timer = setTimeout(() => done(null), this.timeoutMs);
      this.fetchLine(a).then(
        (l) => done(l && typeof l.text === 'string' && l.text.trim() ? l : null),
        () => done(null),
      );
    });
  }

  /** Сохранённые живые фразы с сервера (заменяют прежние). */
  load(lines: readonly SavedLine[]) {
    this.saved.clear();
    for (const l of lines) if (l && typeof l.text === 'string' && l.text.trim()) this.remember(l.key, l.warm, l.text);
  }

  /** Новая живая фраза места: в запас и в недавно сказанные. */
  remember(key: string, warm: boolean, text: string) {
    const slot = slotOf(key, warm);
    const pool = this.saved.get(slot) ?? [];
    if (!pool.includes(text)) pool.push(text);
    this.saved.set(slot, pool);
  }

  /** Фраза сказана — не повторять её ближайшие `TOUCH_RECENT` раз в этом месте. */
  said(key: string, warm: boolean, text: string) {
    const slot = slotOf(key, warm);
    const r = (this.recent.get(slot) ?? []).filter((t) => t !== text);
    r.push(text);
    this.recent.set(slot, r.slice(-TOUCH_RECENT));
  }

  /** Фраза вместо живой: случайная из сохранённых и заготовки `fallback`, кроме недавно сказанных. */
  pick(key: string, warm: boolean, fallback: string, rnd = Math.random): string {
    const slot = slotOf(key, warm);
    const pool = [...new Set([...(this.saved.get(slot) ?? []), fallback])];
    const keep = Math.min(TOUCH_RECENT, pool.length - 1);
    const recent = keep > 0 ? (this.recent.get(slot) ?? []).slice(-keep) : [];
    const fresh = pool.filter((t) => !recent.includes(t));
    const from = fresh.length ? fresh : pool;
    const text = from[Math.min(from.length - 1, Math.floor(rnd() * from.length))];
    this.said(key, warm, text);
    return text;
  }
}

function slotOf(key: string, warm: boolean): string {
  return `${key}.${warm ? 'high' : 'low'}`;
}
