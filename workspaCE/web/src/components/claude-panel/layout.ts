import { useSyncExternalStore } from 'react';

/** Сенсорный экран без мыши (телефон): Enter там переносит строку. */
export const TOUCH = window.matchMedia('(hover: none) and (pointer: coarse)');
/** Узкий экран (телефон, узкое окно ПК) — правила `@media (max-width: 860px)` в styles/*.css. */
export const NARROW = window.matchMedia('(max-width: 860px)');
const onNarrow = (cb: () => void) => {
  NARROW.addEventListener('change', cb);
  return () => NARROW.removeEventListener('change', cb);
};
export const useNarrow = () => useSyncExternalStore(onNarrow, () => NARROW.matches);

/** Телефон: шапка чата свёрнута на время чтения (класс .reading у .claude). Шапка — слой поверх ленты
 *  (.claude-top), он уезжает сдвигом: размер ленты и прокрутка не меняются, текст стоит.
 *  Низ чата в том же режиме — только поле ввода (футер и быстрые действия скрыты, CSS): композер ниже на
 *  --composer-gap, лента выше на столько же, а её отступ снизу растёт на столько же — прокручиваемый
 *  запас (scrollHeight − clientHeight) и scrollTop прежние, текст стоит и у самого низа. Снятие класса
 *  (здесь, фокусом нативного поля) возвращает всё одним пересчётом стилей. */
export function setReadingMode(root: Element | null | undefined, on: boolean) {
  if (!root || root.classList.contains('reading') === on) return;
  const composer = on && root instanceof HTMLElement ? root.querySelector<HTMLElement>('.composer') : null;
  if (!composer) {
    root.classList.toggle('reading', on);
    return;
  }
  const style = (root as HTMLElement).style;
  // Пока разница не измерена — отступ с запасом (вся высота композера): запас прокрутки на замере только
  // растёт, и браузер не поджимает scrollTop у самого низа.
  const before = composer.offsetHeight;
  style.setProperty('--composer-gap', `${before}px`);
  root.classList.add('reading');
  style.setProperty('--composer-gap', `${Math.max(0, before - composer.offsetHeight)}px`);
}

/** Телефон: ящик шапки чата открыт — на время сессии страницы (по умолчанию закрыт). */
const DRAWER_KEY = 'desk.chatDrawer';
export function readDrawerOpen(): boolean {
  try {
    return sessionStorage.getItem(DRAWER_KEY) === '1';
  } catch {
    return false;
  }
}
export function writeDrawerOpen(open: boolean) {
  try {
    sessionStorage.setItem(DRAWER_KEY, open ? '1' : '0');
  } catch {
    // хранилище недоступно — состояние живёт до перезагрузки
  }
}

/** Телефон: высота слоя кнопок над лентой стала h — отступ ленты сверху под неё. Лента внизу — остаётся
 *  внизу; в середине истории — видимое на месте (отступ вырос сверху — прокрутка на столько же дальше). */
export function setDrawerInset(root: HTMLElement, h: number) {
  const prev = Number.parseFloat(root.style.getPropertyValue('--drawer-h')) || 0;
  if (Math.abs(h - prev) < 0.5) return;
  const chat = root.querySelector<HTMLElement>('.chat');
  const atEnd = chat ? chat.scrollHeight - chat.scrollTop - chat.clientHeight <= 2 : false;
  const top = chat?.scrollTop ?? 0;
  root.style.setProperty('--drawer-h', `${h}px`);
  if (!chat) return;
  if (atEnd) chat.scrollTop = chat.scrollHeight;
  else if (top > 0) chat.scrollTop = top + h - prev;
}
