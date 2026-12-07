// «Сейчас печатают»: пока в поле ввода идут нажатия (и TYPING_IDLE_MS после последнего), окно не
// тратит кадры на второстепенное. В WebKitGTK без DMA-BUF любой кадр — перерисовка всего окна, и
// каждый лишний кадр (тикающий таймер, анимация, дельта стрима) отнимает время у нажатых клавиш.
// - идущие CSS-анимации ставятся на паузу через Web Animations (`Animation.pause()`): трогаются только
//   сами анимированные элементы. Атрибут на <html> с правилом `:root[data-typing] *` пересчитывал стили
//   всего документа дважды за серию нажатий (~40 мс на слабом процессоре — на первом же символе);
// - typingNow() — таймеры и стрим откладывают обновления (onTypingEnd — догнать после паузы).

import { smoothMotion } from './motion.ts';

/** Сколько ещё считаем, что печатают, после последнего нажатия, мс. */
export const TYPING_IDLE_MS = 1200;

let until = 0;
let timer: ReturnType<typeof setTimeout> | null = null;
const listeners = new Set<() => void>();
let paused: Animation[] = [];

function pauseAnimations() {
  if (typeof document === 'undefined' || typeof document.getAnimations !== 'function') return;
  // Окно рисует через GPU (motion.ts): анимации вводу не мешают — пусть идут.
  if (smoothMotion()) return;
  for (const a of document.getAnimations()) {
    if (a.playState !== 'running') continue;
    a.pause();
    paused.push(a);
  }
}

function resumeAnimations() {
  const list = paused;
  paused = [];
  // Анимация снятого со страницы элемента уже отменена (playState 'idle') — её не трогаем.
  for (const a of list) if (a.playState === 'paused') a.play();
}

function end() {
  timer = null;
  const left = until - Date.now();
  if (left > 0) {
    timer = setTimeout(end, left);
    return;
  }
  resumeAnimations();
  const later = [...deferred.values()];
  deferred.clear();
  for (const fn of later) fn();
  for (const l of [...listeners]) l();
}

/** Отложенное до конца ввода: по ключу — только последнее (десять событий за ввод — одно обновление). */
const deferred = new Map<unknown, () => void>();

/**
 * Обновление, которое подождёт: пока печатают — после конца серии нажатий (одно на ключ), иначе сразу.
 * Для перечитывания данных по событиям панели и таймерам: каждое такое обновление — рендер React,
 * запрос, разбор JSON и кадр (в WebKitGTK — перерисовка всего окна), отнятые у нажатых клавиш.
 */
export function afterTyping(key: unknown, fn: () => void, now = Date.now()): void {
  if (!typingNow(now) || !timer) {
    deferred.delete(key);
    fn();
    return;
  }
  deferred.set(key, fn);
}

/** Нажатие в поле ввода. Дёшево: анимации ставятся на паузу только в начале серии нажатий. */
export function noteTyping(now = Date.now()) {
  until = now + TYPING_IDLE_MS;
  if (timer) return;
  pauseAnimations();
  timer = setTimeout(end, TYPING_IDLE_MS);
}

export function typingNow(now = Date.now()): boolean {
  return now < until;
}

/** Позвать fn, когда серия нажатий кончится; возвращает отписку. */
export function onTypingEnd(fn: () => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}
