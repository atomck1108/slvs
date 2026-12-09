// Курсор сразу в поле чата: при возврате в окно S.L.V.S. (alt-tab в desk-app или во вкладку браузера) и
// при открытии другого проекта — чтобы печатать без лишнего щелчка. Фокус не перехватывается, когда
// человек занят другим: фокус в другом поле ввода, открыт диалог или выпадашка, выделен текст, чата на
// экране нет; на сенсорном экране и узком (телефон) — никогда: всплыла бы экранная клавиатура.
import { useEffect, useLayoutEffect, useRef, type RefObject } from 'react';
import { NARROW, TOUCH } from './layout.ts';

/** Проект, чей чат уже получил фокус при открытии: смена проекта — один раз за переход. */
let seenProject: string | null = null;
/** Прежний композер ушёл с фокусом (подгрузился список сессий, сменилась сессия): новый берёт его. */
let carry = false;
/** Щелчок незадолго до фокуса окна: окно вернули мышью — фокус туда, куда щёлкнули. */
const CLICK_MS = 400;
let lastPointer = -Infinity;
let pointerWatch = false;

const EDITABLE = 'input, textarea, select, [contenteditable]:not([contenteditable="false"])';
/** Открытые диалоги, меню и выпадающие списки панели (все рисуются только открытыми). */
const OVERLAY = 'dialog[open], [role="dialog"], [role="menu"], [role="listbox"], [aria-modal="true"], .mp-backdrop';

const shown = (el: Element) => el.getClientRects().length > 0;

function overlayOpen(): boolean {
  for (const el of document.querySelectorAll(OVERLAY)) if (shown(el)) return true;
  try {
    return !!document.querySelector(':popover-open');
  } catch {
    return false;
  }
}

/** Фокус уже в этом поле: в <textarea> или в нативном поле окна поверх него (`nativeComposer.ts`). */
function ownFocused(el: HTMLTextAreaElement): boolean {
  return document.activeElement === el || !!el.closest('.composer-box')?.classList.contains('native-focus');
}

/** Можно ли поставить курсор в поле `el` сейчас; `byWindow` — повод: окно снова в фокусе. */
function mayFocus(el: HTMLTextAreaElement, byWindow: boolean): boolean {
  if (!el.isConnected || TOUCH.matches || NARROW.matches || ownFocused(el)) return false;
  const r = el.getBoundingClientRect();
  if (r.width < 2 || r.height < 2) return false; // чат закрыт или страница без чата
  const active = document.activeElement;
  if (active instanceof HTMLElement && active !== document.body && (active.matches(EDITABLE) || active.isContentEditable)) return false;
  if (overlayOpen()) return false;
  const sel = window.getSelection();
  if (sel && !sel.isCollapsed) return false; // человек выделил текст — копирует
  return !(byWindow && performance.now() - lastPointer < CLICK_MS);
}

/**
 * Автофокус поля чата композера. `focus` ставит курсор в поле (в конец текста; черновик не трогает).
 * Подключается одним композером на панель — тот чат, что открыт (куратора или агента задачи).
 */
export function useComposerAutofocus(projectId: string, area: RefObject<HTMLTextAreaElement | null>, focus: () => void): void {
  const focusRef = useRef(focus);
  focusRef.current = focus;
  const pending = useRef(false);

  useEffect(() => {
    const el = area.current;
    if (!el) return;
    if (!pointerWatch) {
      pointerWatch = true;
      window.addEventListener('pointerdown', () => (lastPointer = performance.now()), true);
    }
    let timer = 0;
    const attempt = (byWindow: boolean, delay: number) => {
      window.clearTimeout(timer);
      pending.current = true;
      timer = window.setTimeout(() => {
        pending.current = false;
        if (mayFocus(el, byWindow)) focusRef.current();
      }, delay);
    };
    // Проект сменился (или первая загрузка) — курсор в поле его чата; тот же проект — только если
    // прежний композер этой панели был в фокусе.
    const switched = projectId !== seenProject;
    seenProject = projectId;
    const take = carry;
    carry = false;
    if (switched || take) attempt(false, 0);
    // Окно снова в фокусе. Браузер сам возвращает фокус элементу, где он был, — проверяем после него.
    const onFocus = () => attempt(true, 60);
    const onVisible = () => {
      if (document.visibilityState === 'visible') attempt(true, 60);
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  // Уход композера: поле ещё в документе только в очистке layout-эффекта (пассивные — уже после удаления).
  useLayoutEffect(() => {
    const el = area.current;
    return () => {
      carry = pending.current || (!!el && ownFocused(el));
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
}
