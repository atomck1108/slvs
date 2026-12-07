import { useEffect, useRef } from 'react';

/**
 * Периодический опрос только во вкладке на экране: в фоне таймер стоит, при возврате — сразу `fn`
 * (если срок прошёл) и снова каждые `ms`. Сервер не опрашивается из свёрнутых окон и фоновых вкладок.
 */
export function useVisibleInterval(fn: () => void, ms: number) {
  const latest = useRef(fn);
  latest.current = fn;
  useEffect(() => {
    let last = Date.now();
    let timer: ReturnType<typeof setInterval> | undefined;
    const run = () => {
      last = Date.now();
      latest.current();
    };
    const sync = () => {
      clearInterval(timer);
      timer = undefined;
      if (document.visibilityState === 'hidden') return;
      if (Date.now() - last >= ms) run();
      timer = setInterval(run, ms);
    };
    sync();
    document.addEventListener('visibilitychange', sync);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', sync);
    };
  }, [ms]);
}
