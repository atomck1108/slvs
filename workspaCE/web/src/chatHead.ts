/**
 * Телефон (узкий экран): шапка чата на время чтения ленты убирается и возвращается внизу.
 *
 * Прячется, когда человек сам прокрутил ленту (палец с инерцией, колесо, клавиши — в любую сторону)
 * в сумме на HEAD_HIDE_PX; возвращается, когда лента у самого низа (до него ≤ HEAD_END_PX) или
 * прокручивать нечего (лента короче экрана). Прокрутки самой ленты (держание низа, якорь при дорисовке
 * старого, отступ под шапку) шапку не прячут, но у низа возвращают.
 */
export const HEAD_HIDE_PX = 40;
export const HEAD_END_PX = 2;

export type HeadState = {
  hidden: boolean;
  /** Сколько px человек прокрутил (по модулю) с последнего возврата шапки. */
  acc: number;
};

export const HEAD_SHOWN: HeadState = { hidden: false, acc: 0 };

export type HeadScroll = {
  /** Сдвиг scrollTop с прошлого события, px. */
  d: number;
  /** scrollHeight - scrollTop - clientHeight. */
  dist: number;
  /** scrollHeight - clientHeight: сколько вообще можно прокрутить. */
  room: number;
  /** Прокрутил человек (а не сама лента). */
  byUser: boolean;
};

/** Что делать с шапкой после события прокрутки. */
export function headStep(s: HeadState, e: HeadScroll): HeadState {
  if (e.room <= HEAD_END_PX || e.dist <= HEAD_END_PX) return s.hidden || s.acc ? HEAD_SHOWN : s;
  if (!e.byUser || s.hidden) return s;
  const acc = s.acc + Math.abs(e.d);
  return { hidden: acc >= HEAD_HIDE_PX, acc };
}
