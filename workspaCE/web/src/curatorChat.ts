// Чат куратора своей доски: за какой сессией следовать и что делать с оборвавшимся потоком.
// Чистые функции (тест: curatorChat.test.ts).

/**
 * Куда перейти чату куратора, если его сессия закончилась, а у проекта уже живой куратор
 * (перезапуск, новая часть разговора, подъём закрытого сообщением): `null` — оставаться.
 * Закрытый чат без живой замены остаётся на экране — его лента видна, новое сообщение поднимет куратора.
 */
export function curatorSuccessor(p: { onCurator: boolean; ended: boolean; selected: string | null; live: string | null }): string | null {
  if (!p.onCurator || !p.ended || !p.live || p.live === p.selected) return null;
  return p.live;
}

/** Событие `curator-session`: перейти на новую сессию, если открыт чат куратора этого проекта. */
export function followCuratorEvent(
  e: { project: string; sessionId: string; previous?: string },
  p: { projectId: string; boardMode: boolean; onCurator: boolean; selected: string | null },
): string | null {
  if (!p.boardMode || e.project !== p.projectId || e.sessionId === p.selected) return null;
  if (p.onCurator || (e.previous !== undefined && e.previous === p.selected)) return e.sessionId;
  return null;
}

/**
 * Поток событий сессии закрылся (EventSource сам больше не переподключается): проверка ответила
 * `status` (`null` — сети нет). Сбой сети или прокси — переподключиться и получить снимок заново
 * (он и есть повтор пропущенного); сессии нет — лента «завершена».
 */
export function streamRetry(status: number | null): 'retry' | 'gone' {
  if (status === null || status === 0 || status === 408 || status === 429 || status >= 502) return 'retry';
  return 'gone';
}
