// Телефон: шапка чата поверх ленты (ящик кнопок, отступ ленты под строкой шапки) и полный экран.
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { FullscreenAnchor, isFullscreen, toggleFullscreen, writeFsAuto, type FeedGeom } from '../../fullscreen.ts';
import { readDrawerOpen, setDrawerInset, useNarrow, writeDrawerOpen } from './layout.ts';

export function usePhoneHead() {
  // Телефон: шапка чата — слой поверх ленты (.claude-top); высота её строки (.claude-head) — отступ сверху
  // у ленты (--drawer-h), чтобы начало истории не пряталось под ней. Ящик под строкой (.claude-drawer)
  // открывается кнопкой и ложится поверх ленты, не меняя отступ: лента и прокрутка стоят.
  const narrow = useNarrow();
  const [drawerOpen, setDrawerOpen] = useState(readDrawerOpen);
  const toggleDrawer = () =>
    setDrawerOpen((o) => {
      writeDrawerOpen(!o);
      return !o;
    });
  const rootRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const root = rootRef.current;
    const head = root?.querySelector<HTMLElement>('.claude-head');
    if (!root || !head) return;
    if (!narrow) {
      root.style.removeProperty('--drawer-h');
      return;
    }
    const sync = () => setDrawerInset(root, head.offsetHeight);
    sync();
    const ro = new ResizeObserver(sync);
    ro.observe(head);
    return () => ro.disconnect();
  }, [narrow]);

  // Телефон: полный экран из вкладки (кнопка в строке шапки). Вход и выход меняют высоту окна чата —
  // лента держится от низа (fullscreen.ts): видимое у поля ввода стоит, у самого низа — остаётся внизу.
  // Выход любым путём (кнопка, «назад», Esc, жест) — событие fullscreenchange, значок кнопки — по нему.
  const [fullscreen, setFullscreen] = useState(isFullscreen);
  const fsAnchor = useRef<FullscreenAnchor | null>(null);
  useEffect(() => {
    const root = rootRef.current;
    if (!narrow || !root) return;
    const anchor = new FullscreenAnchor();
    fsAnchor.current = anchor;
    const chat = () => root.querySelector<HTMLElement>('.chat');
    const geom = (): FeedGeom | null => {
      const el = chat();
      return el ? { scrollTop: el.scrollTop, scrollHeight: el.scrollHeight, clientHeight: el.clientHeight, h: root.clientHeight } : null;
    };
    const apply = (top: number | null) => {
      const el = chat();
      if (el && top !== null && Math.abs(el.scrollTop - top) > 0.5) el.scrollTop = top;
    };
    const g0 = geom();
    if (g0) anchor.scroll(g0);
    setFullscreen(isFullscreen());
    const onScroll = (e: Event) => {
      if (!(e.target instanceof Element) || !e.target.classList.contains('chat')) return;
      const g = geom();
      if (g) anchor.scroll(g);
    };
    const ro = new ResizeObserver(() => {
      const g = geom();
      if (g) apply(anchor.resize(g, performance.now()));
    });
    const onMode = () => {
      setFullscreen(isFullscreen());
      apply(anchor.mode(geom(), performance.now()));
    };
    root.addEventListener('scroll', onScroll, { capture: true, passive: true });
    ro.observe(root);
    document.addEventListener('fullscreenchange', onMode);
    return () => {
      root.removeEventListener('scroll', onScroll, { capture: true });
      ro.disconnect();
      document.removeEventListener('fullscreenchange', onMode);
      fsAnchor.current = null;
    };
  }, [narrow]);
  const toggleFs = () => {
    fsAnchor.current?.mode(null, performance.now());
    // Кнопка — явный выбор: вошли — автовход по касанию включён, вышли — выключен.
    writeFsAuto(localStorage, !isFullscreen());
    void toggleFullscreen();
  };
  return { narrow, rootRef, drawerOpen, toggleDrawer, fullscreen, toggleFs };
}
