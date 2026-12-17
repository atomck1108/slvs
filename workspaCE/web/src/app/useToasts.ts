import { useCallback, useState } from 'react';
import type { ToastTone } from '../desk.ts';
import { FX_MS } from '../fx.ts';

export interface Toast {
  id: number;
  text: string;
  tone: ToastTone;
  /** Уходит: последние FX_MS.fast мс перед снятием (fx.css — тает в плавном режиме). */
  leaving?: boolean;
}

/** Всплывающие сообщения внизу окна: не больше четырёх, ошибка держится дольше. */
export function useToasts() {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const notify = useCallback((text: string, tone: ToastTone = 'info') => {
    const id = Date.now() + Math.random();
    const life = tone === 'error' ? 7000 : 3500;
    setToasts((list) => [...list.slice(-3), { id, text, tone }]);
    setTimeout(() => setToasts((list) => list.map((t) => (t.id === id ? { ...t, leaving: true } : t))), life - FX_MS.fast);
    setTimeout(() => setToasts((list) => list.filter((t) => t.id !== id)), life);
  }, []);
  return { toasts, notify };
}
