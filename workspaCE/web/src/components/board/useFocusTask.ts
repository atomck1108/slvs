import { useEffect, useState } from 'react';
import type { BoardState } from '../../../../shared/types.ts';

/** Свёрнутая Done и карточка из ссылки «#12» (подсветка и прокрутка к ней). */
export function useFocusTask(data: BoardState | null) {
  // Done свёрнута до заголовков, пока не раскрыли (раскрытие — на этом устройстве).
  const [doneOpen, setDoneOpen] = useState(false);
  // Переход по ссылке «#12» из чата: #/p/<проект>/board?task=12 — карточка подсвечивается.
  const [focusNumber, setFocusNumber] = useState<number | null>(null);
  useEffect(() => {
    const read = () => {
      const m = /[?&]task=(\d+)/.exec(location.hash);
      setFocusNumber(m ? Number(m[1]) : null);
    };
    read();
    window.addEventListener('hashchange', read);
    return () => window.removeEventListener('hashchange', read);
  }, []);
  useEffect(() => {
    if (focusNumber === null || !data) return;
    const t = data.tasks.find((x) => x.number === focusNumber);
    if (t?.status === 'done') setDoneOpen(true);
    const id = setTimeout(() => document.querySelector(`[data-task-number="${focusNumber}"]`)?.scrollIntoView({ block: 'center', behavior: 'smooth' }), 50);
    return () => clearTimeout(id);
  }, [focusNumber, data]);
  return { doneOpen, setDoneOpen, focusNumber };
}
