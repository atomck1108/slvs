import { useCallback, useEffect, useRef, useState } from 'react';
import { chatEntryOf, type ChatEntry } from '../taskChat.ts';
import { chatNavState, depthOf, isChatEntry, isInstalledDisplay, pageNavState, popAction, sameChat } from '../navHistory.ts';
import { readFsAuto, toggleFullscreen, wantsAutoFullscreen } from '../fullscreen.ts';

/**
 * Телефон: «назад» листает панель из истории, а не выводит из полного экрана. Каждая запись
 * истории помнит глубину панели; каждое переключение чата — своя запись с описанием чата:
 * «назад» (системная и «←» в шапке чата) открывает прежний чат или, если под ним страница,
 * закрывает чат и возвращает на неё. На первой странице установленного приложения под ногами
 * лежит запасная копия-упор: «назад» снимает её и остаётся на месте. В обычной вкладке браузера
 * упора нет — там «назад» уходит со страницы, как и положено (`navHistory.ts`).
 */
export function usePhoneHistory(narrow: boolean, setClaudeOpen: (open: boolean) => void) {
  const depthRef = useRef(0);
  const chatPushed = useRef(false);
  const [installed] = useState(() => isInstalledDisplay((q) => window.matchMedia?.(q)?.matches === true));
  // Чат из записи истории без новой записи («назад» к прежнему чату); задаётся в useChatRouting, у showChat.
  const restoreChat = useRef<(e: ChatEntry) => void>(() => {});
  const keepFloor = useCallback(() => {
    history.pushState(pageNavState(history.state, depthRef.current), '');
  }, []);
  useEffect(() => {
    if (!narrow) return;
    const d = depthOf(history.state);
    depthRef.current = d;
    if (!(history.state as { desk?: unknown } | null)?.desk) history.replaceState(pageNavState(history.state, d), '');
  }, [narrow]);
  useEffect(() => {
    // Установленное приложение начинается с упора: первый же «назад» упирается в него.
    if (!narrow || !installed) return;
    keepFloor();
  }, [narrow, installed, keepFloor]);
  useEffect(() => {
    if (!narrow) return;
    // Ссылки панели — записи истории с глубиной; возврат по истории глубину уже несёт.
    const onHash = () => {
      const st = history.state as { desk?: unknown } | null;
      if (st?.desk) {
        depthRef.current = depthOf(st);
        return;
      }
      depthRef.current += 1;
      history.replaceState(pageNavState(st, depthRef.current), '');
    };
    window.addEventListener('hashchange', onHash);
    return () => window.removeEventListener('hashchange', onHash);
  }, [narrow]);
  useEffect(() => {
    if (!narrow) return;
    // «Назад» на запись чата — этот чат (без новой записи); на запись страницы — чат закрывается
    // (страница и проект остаются прежними); дошёл до первой страницы — под ногами снова упор,
    // и следующий «назад» тоже не выйдет из приложения.
    const onPop = (e: PopStateEvent) => {
      const a = popAction(e.state, installed);
      // Чужая запись — это переход по ссылке-якорю: браузер шлёт popstate раньше hashchange,
      // а глубину новой страницы и упор назначит обработчик hashchange (иначе «назад» потом
      // возвращал бы на ту же страницу).
      if (a.kind === 'foreign') return;
      depthRef.current = a.depth;
      if (a.kind === 'chat') {
        chatPushed.current = true;
        if (a.entry) restoreChat.current(a.entry);
        else setClaudeOpen(true);
        return;
      }
      if (chatPushed.current) {
        chatPushed.current = false;
        setClaudeOpen(false);
      }
      if (a.floor) keepFloor();
    };
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }, [narrow, installed, setClaudeOpen, keepFloor]);
  /**
   * Телефон: переход на страницу кодом (`location.hash = …`) — запись страницы с глубиной сразу,
   * а не в hashchange: запись чата, положенная следом, иначе осталась бы над «голой» записью,
   * на которой «назад» не закрывал бы чат.
   */
  const goHash = useCallback(
    (hash: string) => {
      const was = location.href;
      location.hash = hash;
      if (!narrow || location.href === was) return;
      depthRef.current += 1;
      history.replaceState(pageNavState(history.state, depthRef.current), '');
    },
    [narrow],
  );
  /** Телефон: переключение чата — своя запись истории (тот же чат повторно — без записи). */
  const pushChat = useCallback(
    (e: ChatEntry) => {
      if (!narrow) return;
      if (chatPushed.current && sameChat(chatEntryOf(history.state), e)) return;
      chatPushed.current = true;
      history.pushState(chatNavState(history.state, e), '');
      depthRef.current = depthOf(history.state);
    },
    [narrow],
  );
  /** «←» в шапке чата на телефоне — то же, что системная «назад»: прежний чат или страница. */
  const backFromChat = useCallback(() => {
    if (narrow && chatPushed.current && isChatEntry(history.state)) history.back();
    else setClaudeOpen(false);
  }, [narrow, setClaudeOpen]);
  // Телефон: полный экран по умолчанию. Установленный ярлык с display: fullscreen уже на весь экран
  // (canFullscreen = false); пока он не обновился или панель открыта во вкладке, первое касание включает
  // полный экран документа, а после выхода системной «назад» его возвращает следующее касание.
  useEffect(() => {
    if (!narrow) return;
    const onTap = () => {
      if (wantsAutoFullscreen(readFsAuto(localStorage))) void toggleFullscreen();
    };
    document.addEventListener('pointerup', onTap, true);
    return () => document.removeEventListener('pointerup', onTap, true);
  }, [narrow]);
  return { depthRef, chatPushed, restoreChat, goHash, pushChat, backFromChat };
}
