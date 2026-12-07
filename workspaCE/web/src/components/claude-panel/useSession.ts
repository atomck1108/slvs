import { useCallback, useEffect, useReducer, useState } from 'react';
import type { SessionEvent, ChatItemsPage } from '../../../../shared/types.ts';
import { api } from '../../api.ts';
import { typingNow } from '../../typing.ts';
import { streamRetry } from '../../curatorChat.ts';
import { EMPTY_VIEW, OLDER_PAGE, cacheTail, cacheView, reduce, viewCache } from './sessionView.ts';

export function useSession(sessionId: string | null) {
  const [view, dispatch] = useReducer(reduce, EMPTY_VIEW);
  // Поток событий оборвался и переподключается (после переподключения сервер шлёт снимок заново —
  // это и есть повтор пропущенного).
  const [reconnecting, setReconnecting] = useState(false);
  useEffect(() => {
    dispatch({ type: 'restore', view: { ...((sessionId && viewCache.get(sessionId)) || EMPTY_VIEW), sid: sessionId } });
    setReconnecting(false);
    if (!sessionId) return;
    const url = `/api/claude/sessions/${sessionId}/stream`;
    let source: EventSource | null = null;
    let stopped = false;
    let retries = 0;
    let retryTimer = 0;
    // События стрима (дельты идут десятками в секунду) копим и применяем раз в кадр:
    // одна перерисовка ленты на кадр, а не на каждую дельту.
    let queue: SessionEvent[] = [];
    let frame = 0;
    let timer = 0;
    const flush = () => {
      cancelAnimationFrame(frame);
      clearTimeout(timer);
      frame = timer = 0;
      const events = queue;
      queue = [];
      if (events.length) dispatch({ type: 'batch', events });
    };
    // EventSource сдался (ответ не 200): сессии нет — лента завершена; сбой сети или прокси —
    // подключиться снова через паузу.
    const probe = async () => {
      let status: number | null = null;
      const ctrl = new AbortController();
      try {
        status = (await fetch(url, { signal: ctrl.signal })).status;
      } catch {
        status = null;
      }
      ctrl.abort();
      if (stopped) return;
      if (streamRetry(status) === 'gone') {
        setReconnecting(false);
        dispatch({ type: 'gone' });
        viewCache.delete(sessionId);
        return;
      }
      setReconnecting(true);
      retryTimer = window.setTimeout(connect, Math.min(15_000, 1000 * 2 ** retries++));
    };
    const connect = () => {
      if (stopped) return;
      const es = new EventSource(url);
      source = es;
      es.onopen = () => {
        retries = 0;
        setReconnecting(false);
      };
      es.onmessage = (e) => {
        let event: SessionEvent;
        try {
          event = JSON.parse(e.data as string) as SessionEvent;
        } catch {
          return; // пинги
        }
        // Снимок заменяет всё накопленное до него.
        if (event.type === 'snapshot') queue = [];
        queue.push(event);
        // В фоне rAF не тикает — там хватит таймера. Пока печатают — тоже таймер и реже (TYPING_FLUSH_MS):
        // каждый кадр стрима в WebKitGTK — перерисовка всего окна, отнятая у нажатых клавиш.
        if (frame || timer) return;
        if (document.hidden) timer = window.setTimeout(flush, 100);
        else if (typingNow()) timer = window.setTimeout(flush, TYPING_FLUSH_MS);
        else frame = requestAnimationFrame(flush);
      };
      es.onerror = () => {
        if (stopped || source !== es) return;
        // Обрыв: EventSource переподключается сам и получит свежий снимок.
        if (es.readyState === EventSource.CONNECTING) {
          setReconnecting(true);
          return;
        }
        flush();
        es.close();
        source = null;
        void probe();
      };
    };
    connect();
    return () => {
      stopped = true;
      source?.close();
      clearTimeout(retryTimer);
      cancelAnimationFrame(frame);
      clearTimeout(timer);
    };
  }, [sessionId]);
  useEffect(() => {
    // Только лента своей сессии (после смены id первый рендер ещё со старой).
    const id = view.sid;
    if (id && id === sessionId && view.state && !view.gone) {
      cacheView(id, cacheTail(view));
    }
  }, [view, sessionId]);
  const loadOlder = useCallback(async () => {
    const first = view.items[0];
    if (!sessionId || !first || view.older <= 0) return false;
    try {
      const page = await api<ChatItemsPage>(`/api/claude/sessions/${sessionId}/items?before=${encodeURIComponent(first.id)}&limit=${OLDER_PAGE}`);
      dispatch({ type: 'prepend', page });
      return page.items.length > 0;
    } catch {
      return false;
    }
  }, [sessionId, view.items, view.older]);
  return { view, loadOlder, reconnecting };
}

/** Как часто применять события стрима, пока в поле ввода печатают, мс. */
const TYPING_FLUSH_MS = 1000;
