// Кнопка «Чат» задачи — одна на всё приложение: карточки доски (свои и Redmine), строки и страницы
// задач. У задачи один чат, кнопка есть всегда (даже без сессии): чат открывается справа (`app/useChatRouting.ts`,
// `openTaskChat` в DeskContext). Нажатие не доходит до карточки или строки под ней.
import type { MouseEvent } from 'react';
import { useDesk, type TaskChatTarget } from '../desk.ts';
import { t as tr } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';

export function TaskChatButton({ target, className = '' }: { target: TaskChatTarget; className?: string }) {
  const { openTaskChat } = useDesk();
  return (
    <button
      type="button"
      className={`btn small task-chat-btn ${className}`.trim()}
      onClick={(e: MouseEvent) => {
        e.stopPropagation();
        e.preventDefault();
        openTaskChat(target);
      }}
      title={tr('board.chat.title')}
    >
      <Icon name="claude" /> {tr('board.chat.label')}
    </button>
  );
}

/**
 * Нажатие на саму карточку или строку задачи открывает её чат. Кнопки, ссылки, поля, чипы-кнопки
 * и выделенный текст — свои: по ним чат не открывается.
 */
export function opensTaskChat(e: MouseEvent): boolean {
  if (e.button !== 0 || e.defaultPrevented || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return false;
  const t = e.target as Element | null;
  if (!t || t.closest('button, a, input, select, textarea, label, summary, details, [role="button"], [role="menu"], [contenteditable="true"], .no-chat')) return false;
  return !(window.getSelection?.()?.toString() ?? '');
}
