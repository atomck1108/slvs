import { useEffect, useState, type PointerEvent as ReactPointerEvent } from 'react';
import { useLocalStorage } from '../api.ts';

/** Панель Claude не уже этого (px). */
const CLAUDE_MIN_W = 340;

/** Ширина панели Claude: своя на доске (по умолчанию ~40 % экрана) и на остальных страницах. */
export function useClaudeWidth(onBoardPage: boolean) {
  const [claudeW, setClaudeW] = useLocalStorage<number | null>('desk.claudeWidth', null);
  const [claudeWBoard, setClaudeWBoard] = useLocalStorage<number | null>('desk.claudeWidth.board', null);
  const [winW, setWinW] = useState(() => window.innerWidth);
  useEffect(() => {
    const on = () => setWinW(window.innerWidth);
    window.addEventListener('resize', on);
    return () => window.removeEventListener('resize', on);
  }, []);
  const [dragW, setDragW] = useState<number | null>(null);

  const maxW = Math.max(CLAUDE_MIN_W, Math.round(winW * 0.7));
  const claudeWidth = Math.min(maxW, Math.max(CLAUDE_MIN_W, dragW ?? (onBoardPage ? claudeWBoard : claudeW) ?? (onBoardPage ? Math.round(winW * 0.4) : 460)));
  // Перетаскивание левого края панели: ширина считается от правого края окна.
  const startResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    let last = claudeWidth;
    const move = (ev: PointerEvent) => {
      last = Math.min(maxW, Math.max(CLAUDE_MIN_W, window.innerWidth - ev.clientX));
      setDragW(last);
    };
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      document.body.classList.remove('col-resizing');
      setDragW(null);
      (onBoardPage ? setClaudeWBoard : setClaudeW)(last);
    };
    document.body.classList.add('col-resizing');
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };
  /** Двойной щелчок по краю — ширина по умолчанию. */
  const resetWidth = () => (onBoardPage ? setClaudeWBoard : setClaudeW)(null);
  return { claudeWidth, startResize, resetWidth };
}
