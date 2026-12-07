// Локальные реплики инициативы компаньона: быстро и без запросов. Попадают в сборки для передачи,
// поэтому нейтральные и приличные — без стиля владельца, обращений и личных данных (стиль и персонаж
// владельца — только в «живых репликах», `/api/companion/line`). `{task}` — номер или название задачи,
// `{fact}` — факт о хозяине из записок куратора (подставляется на лету, в сборки не попадает).

import type { Emotion } from './tags.ts';

export type Occasion = 'silence' | 'greeting' | 'work' | 'done' | 'failed' | 'return' | 'remember';
/** Как вспомнить факт: событие сегодня, скоро, недавно было или просто «помню». */
export type RecallKind = 'today' | 'soon' | 'past' | 'plain';
export type DayPart = 'morning' | 'day' | 'evening' | 'night';

export interface LineSet {
  emotion: Emotion;
  /** Движения на выбор (закрытое по симпатии аватар пропустит). */
  motions: string[];
  lines: string[];
}

export const GREETINGS: Record<DayPart, LineSet> = {
  morning: { emotion: 'happy', motions: ['wave', 'stretch'], lines: ['Доброе утро! Начнём?', 'Утро! Кофе уже есть?', 'Доброе утро. Посмотрим, что на доске.', 'С добрым утром — день только начинается.'] },
  day: { emotion: 'happy', motions: ['wave', 'nod'], lines: ['Добрый день!', 'Привет! Я тут, если что.', 'Добрый день. Доска на месте, я тоже.', 'О, привет! Продолжаем?'] },
  evening: { emotion: 'relaxed', motions: ['wave', 'sway'], lines: ['Добрый вечер!', 'Вечер добрый. Немного поработаем?', 'Привет! Вечер — самое время закончить начатое.', 'Добрый вечер. Я рядом.'] },
  night: { emotion: 'relaxed', motions: ['yawn', 'wave'], lines: ['Доброй ночи… не засиживайся слишком долго.', 'Ночь, а мы работаем.', 'Привет. Поздно уже, но я тут.', 'Ночная смена? Я с тобой.'] },
};

export const LINES: Record<Exclude<Occasion, 'greeting' | 'remember'>, LineSet> = {
  silence: {
    emotion: 'relaxed',
    motions: ['glance', 'stretch', 'sway', 'think'],
    lines: ['Тихо как-то… Я тут, если понадоблюсь.', 'Время подумать? Не буду мешать.', 'Может, перерыв и немного воды?', 'Я пока посмотрю на доску.', 'Если что — я рядом.', 'Хорошо сидим. Тихо.'],
  },
  work: {
    emotion: 'relaxed',
    motions: ['think', 'glance'],
    lines: ['{task} всё ещё в работе — агент старается.', 'Агент давно трудится над {task}.', '{task} идёт долго, но идёт.', 'Посматриваю за {task} — пока работает.'],
  },
  done: {
    emotion: 'happy',
    motions: ['cheer', 'clap', 'tummy'],
    lines: ['{task} влита — отлично!', 'Готово: {task}.', 'Ура, {task} закрыта.', '{task} в Done. Так держать!'],
  },
  failed: {
    emotion: 'sad',
    motions: ['facepalm', 'shrug'],
    lines: ['{task}: что-то пошло не так.', 'У {task} ошибка — стоит взглянуть.', '{task} споткнулась. Бывает.', 'Похоже, {task} не прошла проверки.'],
  },
  return: {
    emotion: 'happy',
    motions: ['wave', 'jump'],
    lines: ['С возвращением!', 'Снова здесь — отлично, я ждала.', 'Привет снова! Пока тебя не было, я присматривала за доской.', 'Продолжаем?'],
  },
};

/** Вспомнить факт о хозяине: `{fact}` — суть факта без даты. */
export const REMEMBER: Record<RecallKind, LineSet> = {
  today: { emotion: 'happy', motions: ['point', 'nod'], lines: ['Сегодня же {fact}! Я помню.', 'Напоминаю: сегодня {fact}.'] },
  soon: { emotion: 'happy', motions: ['think', 'nod'], lines: ['Скоро {fact} — я помню.', 'Уже на днях: {fact}. Готовимся?'] },
  past: { emotion: 'relaxed', motions: ['glance', 'lean'], lines: ['Кстати, как прошло — {fact}?', 'Помню про {fact}. Как всё прошло?'] },
  plain: { emotion: 'relaxed', motions: ['think', 'glance'], lines: ['А я помню: {fact}.', 'Кстати, помню — {fact}.'] },
};

/** Набор фраз повода (`recall` — для `remember`). */
export function lineSet(occasion: Occasion, part: DayPart, recall: RecallKind = 'plain'): LineSet {
  if (occasion === 'greeting') return GREETINGS[part];
  if (occasion === 'remember') return REMEMBER[recall];
  return LINES[occasion];
}

/** Фраза из набора: случайная, не та же, что `last`; `{task}` и `{fact}` — подстановка. */
export function pickLine(set: LineSet, task: string, last: string | null, random: () => number = Math.random): { text: string; motion: string | undefined } {
  const all = set.lines.map((l) => l.replaceAll('{task}', task || 'задача').replaceAll('{fact}', task));
  const pool = all.length > 1 ? all.filter((l) => l !== last) : all;
  const text = pool[Math.floor(random() * pool.length) % pool.length];
  const motion = set.motions.length ? set.motions[Math.floor(random() * set.motions.length) % set.motions.length] : undefined;
  return { text, motion };
}
