import { useCallback, useState } from 'react';
import type { ToastTone } from '../desk.ts';

export interface Toast {
  id: number;
  text: string;
  tone: ToastTone;
}

/** Всплывающие сообщения внизу окна: не больше четырёх, ошибка держится дольше. */
export function useToasts() {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const notify = useCallback((text: string, tone: ToastTone = 'info') => {
    const id = Date.now() + Math.random();
    setToasts((list) => [...list.slice(-3), { id, text, tone }]);
    setTimeout(() => setToasts((list) => list.filter((t) => t.id !== id)), tone === 'error' ? 7000 : 3500);
  }, []);
  return { toasts, notify };
}
