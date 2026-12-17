// Разовые «дружелюбные» анимации: появление нового, переезд карточки, раскрытие, галочка «готово».
// Одна основа на всё приложение (README «Анимации»):
// - длительности и кривая — FX_MS / FX_EASE здесь и --fx-* / --ease-out в base.css (одни и те же числа);
// - CSS-часть (диалоги, полосы, страницы) — styles/fx.css, только под :root[data-motion='smooth'];
// - JS-часть (элементы списков, FLIP, раскрытие <details>) — Web Animations отсюда, только через `fxAllowed()`.
// Анимируются только transform и opacity, всё одноразовое (120–240 мс) и без заливки после конца (fill: none) —
// по окончании у элемента не остаётся transform. Не анимируется:
// - в экономном режиме (нет data-motion="smooth", motion.ts): каждый кадр там — перерисовка всего окна;
// - при «Уменьшить движение» в системе (CSS глушит narrow-motion.css, Web Animations — эта проверка);
// - во время набора текста (typing.ts) — ничего не въезжает и не дёргается под пальцами;
// - то, что было на экране при первой отрисовке или пришло пачкой (история, смена проекта): только 1–3 новых.

import { useLayoutEffect, useRef, type RefObject } from 'react';
import { smoothMotion } from './motion.ts';
import { typingNow } from './typing.ts';

/** Длительности, мс: отклик и выход — fast, появление — base, переезд и рост — slow. */
export const FX_MS = { fast: 120, base: 180, slow: 240 } as const;
/** Быстрый старт и мягкое торможение (= --ease-out в base.css). */
export const FX_EASE = 'cubic-bezier(0.2, 0, 0, 1)';
/** Больше новых элементов за раз — это не «новое сообщение», а перечитанная история: без анимации. */
export const FX_MAX_FRESH = 3;
/** Больше переехавших карточек за раз — перестройка доски (фильтр, проект): без анимации. */
export const FX_MAX_FLIP = 8;

/** Ключевые кадры (только transform и opacity — проверяет fx.test.ts). */
export const FX_KEYFRAMES = {
  /** Новый элемент списка: чуть снизу и из прозрачного. */
  enter: [
    { opacity: 0, transform: 'translateY(6px)' },
    { opacity: 1, transform: 'none' },
  ],
  /** Раскрытое содержимое: чуть сверху. */
  reveal: [
    { opacity: 0, transform: 'translateY(-4px)' },
    { opacity: 1, transform: 'none' },
  ],
  /** Меню и всплывашки: из 96 % от угла привязки. */
  pop: [
    { opacity: 0, transform: 'scale(0.96)' },
    { opacity: 1, transform: 'none' },
  ],
  /** Галочка «готово»: щелчок с лёгким перелётом. */
  check: [
    { opacity: 0, transform: 'scale(0.4)' },
    { opacity: 1, transform: 'scale(1.15)', offset: 0.6 },
    { opacity: 1, transform: 'none' },
  ],
  /** Смена страницы: только прозрачность (transform у контейнера сдвинул бы position: fixed внутри). */
  fade: [{ opacity: 0 }, { opacity: 1 }],
} satisfies Record<string, Keyframe[]>;

function reducedMotion(): boolean {
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** Можно ли сейчас анимировать: плавный режим, без «уменьшить движение», не во время ввода. */
export function fxAllowed(): boolean {
  return smoothMotion() && !typingNow() && !reducedMotion();
}

/** Проиграть разовую анимацию, если можно. */
export function fxPlay(el: Element, keyframes: Keyframe[], ms: number = FX_MS.base): void {
  if (!fxAllowed() || typeof (el as HTMLElement).animate !== 'function') return;
  (el as HTMLElement).animate(keyframes, { duration: ms, easing: FX_EASE });
}

/**
 * Дописанные в конец: элементы после последнего уже известного. Догруженное сверху (до первого известного) и
 * первая отрисовка (известных нет) — не новые.
 */
export function appendedAfterKnown<T>(items: readonly T[], known: (t: T) => boolean): T[] {
  let last = -1;
  for (let i = 0; i < items.length; i++) if (known(items[i])) last = i;
  return last < 0 ? [] : items.slice(last + 1);
}

/**
 * Новые элементы ленты (сообщения, группы инструментов, разделители дней) въезжают снизу — только дописанные
 * в конец после первой отрисовки, по 1–3 за раз. `scope` — что показано (сессия): при смене — всё заново
 * «известно», без анимации. Элементы с `data-fx="off"` (строка «работает…») не анимируются. На каждый рендер —
 * проход по детям контейнера без чтения раскладки.
 */
export function useAppendEnter(box: RefObject<HTMLElement | null>, scope: unknown): void {
  const known = useRef(new WeakSet<Element>());
  const shown = useRef<unknown>(undefined);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const kids = [...el.children].filter((c) => (c as HTMLElement).dataset.fx !== 'off');
    const fresh = shown.current === scope ? appendedAfterKnown(kids, (c) => known.current.has(c)) : [];
    shown.current = scope;
    for (const c of kids) known.current.add(c);
    if (fresh.length <= FX_MAX_FRESH) for (const c of fresh) fxPlay(c, FX_KEYFRAMES.enter);
  });
}

/** Переставленных внутри колонки больше этого — сдвиг от вставки или ухода соседа, а не обмен местами (↑/↓). */
const MAX_REORDER = 2;

/**
 * Что изменилось в раскладке (id → «колонка:номер»): новые id и переехавшие. Переезд — другая колонка; смена
 * номера в той же колонке — только когда переставлены 1–2 карточки (обмен ↑/↓), а не сдвинуты все от
 * вставки сверху. `prev === null` — первая раскладка.
 */
export function placeChanges(prev: ReadonlyMap<string, string> | null, next: ReadonlyMap<string, string>): { fresh: string[]; moved: string[] } {
  if (!prev) return { fresh: [], moved: [] };
  const col = (p: string) => p.slice(0, p.lastIndexOf(':'));
  const fresh: string[] = [];
  const moved: string[] = [];
  const reordered: string[] = [];
  for (const [id, place] of next) {
    const was = prev.get(id);
    if (was === undefined) fresh.push(id);
    else if (col(was) !== col(place)) moved.push(id);
    else if (was !== place) reordered.push(id);
  }
  if (reordered.length <= MAX_REORDER) moved.push(...reordered);
  return { fresh, moved };
}

function byKey(root: HTMLElement, id: string): HTMLElement | null {
  return root.querySelector<HTMLElement>(`[data-fx-key="${CSS.escape(id)}"]`);
}

/**
 * Доска: новая карточка появляется, переехавшая (в другую колонку или на другое место) — плавно едет со старого
 * места (FLIP). `places` — id карточки → место («колонка:номер»), `null` — данных ещё нет; `scope` — проект;
 * у карточки — `data-fx-key={id}`. Старое положение читается до замены DOM (в рендере, только у переехавших и только когда
 * анимировать можно), новое — после (useLayoutEffect).
 */
export function useBoardFx(root: RefObject<HTMLElement | null>, places: ReadonlyMap<string, string> | null, scope: unknown): void {
  const prev = useRef<ReadonlyMap<string, string> | null>(null);
  const shown = useRef(scope);
  const first = useRef(new Map<string, DOMRect>());
  const fresh = useRef<string[]>([]);
  // Другой проект — первая раскладка заново.
  if (shown.current !== scope) {
    shown.current = scope;
    prev.current = null;
  }
  if (places && prev.current !== places) {
    const ch = placeChanges(prev.current, places);
    prev.current = places;
    // Пустые изменения (тот же расклад заново, двойной рендер StrictMode) не стирают собранное.
    if (ch.fresh.length > 0 || ch.moved.length > 0) {
      first.current.clear();
      fresh.current = ch.fresh.length <= FX_MAX_FRESH ? ch.fresh : [];
      const el = root.current;
      if (el && ch.moved.length > 0 && ch.moved.length <= FX_MAX_FLIP && fxAllowed())
        for (const id of ch.moved) {
          const card = byKey(el, id);
          if (card) first.current.set(id, card.getBoundingClientRect());
        }
    }
  }
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    for (const id of fresh.current) {
      const card = byKey(el, id);
      if (card) fxPlay(card, FX_KEYFRAMES.enter);
    }
    fresh.current = [];
    for (const [id, was] of first.current) {
      const card = byKey(el, id);
      if (!card) continue;
      // Старое место было за краем экрана (длинная колонка) — не летит через всю доску, а появляется.
      if (was.bottom < 0 || was.top > innerHeight) {
        fxPlay(card, FX_KEYFRAMES.enter);
        continue;
      }
      const now = card.getBoundingClientRect();
      const dx = was.left - now.left;
      const dy = was.top - now.top;
      if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
      fxPlay(card, [{ transform: `translate(${dx}px, ${dy}px)` }, { transform: 'none' }], FX_MS.slow);
    }
    first.current.clear();
  });
}

/** Значок, сменивший «идёт» на «готово», щёлкает галочкой (смонтированный сразу готовым — нет). */
export function useCheckPop(el: RefObject<HTMLElement | null>, done: boolean): void {
  const was = useRef(done);
  useLayoutEffect(() => {
    if (done && !was.current && el.current) fxPlay(el.current, FX_KEYFRAMES.check, FX_MS.slow);
    was.current = done;
  }, [done, el]);
}

/** Сменилось значение `key` (страница настроек) — содержимое `el` проявляется. Первая отрисовка — нет. */
export function useFadeOnChange(el: RefObject<HTMLElement | null>, key: unknown): void {
  const was = useRef(key);
  useLayoutEffect(() => {
    if (was.current !== key && el.current) fxPlay(el.current, FX_KEYFRAMES.fade, FX_MS.base);
    was.current = key;
  }, [key, el]);
}

let lastSummary: { details: Element; at: number } | null = null;

/**
 * Раскрытие `<details>` (аккордеоны, свёрнутые служебные строки ленты, меню «⋯»): содержимое проявляется —
 * только после щелчка или клавиши по его summary, а не у раскрытых при отрисовке. Один обработчик на документ.
 */
export function installRevealFx() {
  if (typeof document === 'undefined') return;
  const mark = (e: Event) => {
    const s = (e.target as Element | null)?.closest?.('summary');
    if (s?.parentElement?.tagName === 'DETAILS') lastSummary = { details: s.parentElement, at: performance.now() };
  };
  document.addEventListener('click', mark, true);
  document.addEventListener('keydown', mark, true);
  // toggle не всплывает, но его видно на погружении.
  document.addEventListener(
    'toggle',
    (e) => {
      const d = e.target as HTMLDetailsElement;
      if (!(d instanceof HTMLDetailsElement) || !d.open || lastSummary?.details !== d) return;
      if (performance.now() - lastSummary.at > 600) return;
      lastSummary = null;
      const menu = d.classList.contains('bc-more');
      let n = 0;
      for (const c of d.children) {
        if (c.tagName === 'SUMMARY') continue;
        if (++n > 12) break;
        fxPlay(c, menu ? FX_KEYFRAMES.pop : FX_KEYFRAMES.reveal, menu ? FX_MS.fast : FX_MS.base);
      }
    },
    true,
  );
}
