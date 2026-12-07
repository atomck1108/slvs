// Бесконечные CSS-анимации (спиннеры, пульс статуса, точки «работает…»). В WebKitGTK каждая смена
// шага такой анимации — перерисовка всего окна (~40 мс на слабом процессоре), поэтому:
// - фаза у всех общая: startTime = 0 на таймлайне документа, а каждый шаг — ровно ECONOMY_STEP_MS
//   (10 кадров/с: spin 1.2s steps(12); pulse 2s steps(10) — по 10 шагов на каждую половину; точки
//   «работает…» — pulse 1.2s steps(6) с задержками 0,2 и 0,4 с; на целой секунде шаг совпадает и с тиком
//   таймера хода в SessionDiag) — сколько бы спиннеров и точек ни было на экране, их шаги совпадают
//   и стоят одной перерисовки, а не своей у каждого;
// - анимация стоит, пока элемент вне экрана (IntersectionObserver), окно скрыто (document.hidden) или
//   идёт ввод (typing.ts ставит на паузу всё, здесь — не даём включиться раньше конца ввода).
// Новая бесконечная анимация в CSS — только с именем из INFINITE_ANIMATIONS (проверяет cssPerf.test.ts).
// В плавном режиме (motion.ts: окно рисует через GPU) спиннеры крутятся без шагов, точки дышат волной.
import { onTypingEnd, typingNow } from './typing.ts';
import { smoothMotion } from './motion.ts';

/** @keyframes, которые можно крутить бесконечно: за ними следит этот модуль. */
export const INFINITE_ANIMATIONS = ['spin', 'pulse', 'wave'] as const;
const NAMES = new Set<string>(INFINITE_ANIMATIONS);

/**
 * Шаг бесконечных анимаций в экономном режиме, мс: 10 кадров/с. Каждый шаг каждой из них (длительность отрезка
 * @keyframes / steps(N)) и каждая задержка — ровно на этой сетке (проверяет cssPerf.test.ts). Чаще — больше
 * перерисовок окна, пока на экране крутится спиннер (во время ввода анимации всё равно стоят); реже — рывки.
 */
export const ECONOMY_STEP_MS = 100;

const tracked = new Set<Element>();
const offscreen = new WeakSet<Element>();
let io: IntersectionObserver | null = null;

function ours(el: Element): Animation[] {
  return el.getAnimations().filter((a) => NAMES.has((a as CSSAnimation).animationName ?? ''));
}

/** Привязать к общей фазе и пустить. */
function run(a: Animation) {
  if (a.playState === 'paused') a.play();
  if (a.startTime !== 0) a.startTime = 0;
}

function sync(el: Element) {
  if (!el.isConnected) {
    forget(el);
    return;
  }
  // В плавном режиме (motion.ts) анимация идёт на GPU и вводу не мешает — на время ввода не стоит.
  const hold = document.hidden || offscreen.has(el) || (typingNow() && !smoothMotion());
  for (const a of ours(el)) {
    if (hold) {
      if (a.playState === 'running') a.pause();
    } else run(a);
  }
}

function forget(el: Element) {
  tracked.delete(el);
  io?.unobserve(el);
}

function onStart(e: AnimationEvent) {
  if (!NAMES.has(e.animationName) || !(e.target instanceof Element)) return;
  const el = e.target;
  // Снятые со страницы элементы (спиннер исчез) — убрать из наблюдения.
  for (const t of tracked) if (!t.isConnected) forget(t);
  if (!tracked.has(el)) {
    tracked.add(el);
    io?.observe(el);
  }
  sync(el);
}

function onEnd(e: AnimationEvent) {
  if (NAMES.has(e.animationName) && e.target instanceof Element && !ours(e.target).length) forget(e.target);
}

let installed = false;

export function installAnimationGate() {
  if (installed || typeof document === 'undefined' || typeof document.getAnimations !== 'function') return;
  installed = true;
  if (typeof IntersectionObserver === 'function') {
    io = new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (e.isIntersecting) offscreen.delete(e.target);
        else offscreen.add(e.target);
        sync(e.target);
      }
    });
  }
  document.addEventListener('animationstart', onStart, true);
  document.addEventListener('animationcancel', onEnd, true);
  document.addEventListener('visibilitychange', () => tracked.forEach(sync));
  onTypingEnd(() => tracked.forEach(sync));
}
