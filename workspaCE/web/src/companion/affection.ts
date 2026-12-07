// Симпатия компаньона на вебе: какие движения открыты, как рисовать сердечко (касания —
// `touch.ts`). Уровень и пороги приходят с сервера (`companion/affection.rs`). Чистые функции
// (тест: companion.test.ts).

import type { Reaction } from './reactions.ts';

export type Levels = Readonly<Record<string, number>>;

export function motionLevel(name: string, levels: Levels): number {
  return levels[name] ?? 0;
}

export function motionOpen(name: string, level: number, levels: Levels): boolean {
  return level >= motionLevel(name, levels);
}

/**
 * Реплика с учётом уровня. Тег из ответа куратора с закрытым движением — отказ: аватар мотает
 * головой и подсказывает порог. Реакция доски или тычок — закрытое движение просто не играется.
 */
export function gate(cue: Reaction, level: number, levels: Levels): Reaction {
  if (!cue.motion || motionOpen(cue.motion, level, levels)) return cue;
  if (cue.fromTag) return { ...cue, emotion: 'sad', motion: 'shake', say: cue.say ?? `«${cue.motion}» — с ${motionLevel(cue.motion, levels)} ❤` };
  const rest: Reaction = { ...cue };
  delete rest.motion;
  return rest;
}

/** Доля заливки сердечка 0…1. */
export function heartFill(level: number, max = 100): number {
  if (!Number.isFinite(level) || max <= 0) return 0;
  return Math.min(1, Math.max(0, level / max));
}
