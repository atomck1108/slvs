// Плавность анимаций. Окно S.L.V.S. (WebKitGTK) с DMA-BUF и композитингом рисует через GPU: спиннер и
// аватар идут на частоте экрана и не мешают вводу. Без них (`ui.renderMode` dmabuf-off/compositing-off,
// драйвер NVIDIA) каждый кадр — перерисовка всего окна, и тогда остаётся экономный режим: спиннеры,
// пульс и точки шагами по 10 кадров/с на общей фазе (anim.ts), аватар 30 кадров/с (4 — пока печатают),
// всё стоит во время ввода.
// Браузер и телефон (нет окна — `running: null`) рисуют плавно.
//
// Режим ставится один раз при запуске атрибутом `data-motion="smooth"` на <html> (не переключается —
// пересчёта стилей всего документа во время работы нет).

import { api } from './api.ts';

let smooth = false;

/** Плавный режим: анимации на частоте экрана, без пауз на время ввода. */
export function smoothMotion(): boolean {
  return smooth;
}

/** Решение по ответу `GET /api/ui/render-mode`: `running` — режим окна, `null` — открыто не в окне. */
export function smoothFrom(view: unknown): boolean {
  if (!view || typeof view !== 'object') return false;
  const running = (view as { running?: unknown }).running;
  if (running === null) return true;
  if (!running || typeof running !== 'object') return false;
  return (running as { smooth?: unknown }).smooth === true;
}

export function setSmoothMotion(on: boolean) {
  smooth = on;
  if (typeof document === 'undefined') return;
  if (on) document.documentElement.dataset.motion = 'smooth';
  else delete document.documentElement.dataset.motion;
}

/** Узнать режим окна у сервера (до ответа — экономный). */
export function installMotionMode() {
  api<unknown>('/api/ui/render-mode')
    .then((v) => setSmoothMotion(smoothFrom(v)))
    .catch(() => {});
}
