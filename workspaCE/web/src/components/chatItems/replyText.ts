// Текст ответа модели в ленте: сборка может убрать из него свою разметку (`ext.ts`, `useChatExtras`).
import { createContext } from 'react';

export interface ReplyText {
  /** Что показать в ленте. */
  shown: string;
  /** Ответ без текста для ленты: пометка вместо пустого хода (подпись и подсказка). */
  note?: { label: string; title: string };
}

/** Фильтр текста ответа; `streaming` — ответ ещё печатается. */
export type ReplyTextFilter = (text: string, streaming: boolean) => ReplyText;

/** Фильтр ответов этой ленты; null — текст как есть. */
export const ReplyTextContext = createContext<ReplyTextFilter | null>(null);
