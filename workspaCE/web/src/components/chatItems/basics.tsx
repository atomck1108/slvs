import type { ReactNode } from 'react';
import type { PermissionAnswer } from '../../../../shared/types.ts';
import { formatFullTime, formatTime } from '../../format.ts';

export type Answer = (requestId: string, answer: PermissionAnswer) => Promise<void>;

/** Местное время события: «14:05», «вчера 14:05»; в подсказке — полные дата и время с секундами. */
/** Три точки «работает…» (styles/chat-feed.css `.typing`: волна в плавном режиме, по очереди шагами по 100 мс — в экономном). */
export function TypingDots() {
  return (
    <span className="typing" aria-hidden="true">
      <i />
      <i />
      <i />
    </span>
  );
}

export function TimeStamp({ ts, className = '', children }: { ts: string | null | undefined; className?: string; children?: ReactNode }) {
  const text = formatTime(ts);
  if (!text) return null;
  return (
    <time
      className={`msg-time${className ? ` ${className}` : ''}`}
      dateTime={ts ?? undefined}
      title={formatFullTime(ts)}
    >
      {text}
      {children}
    </time>
  );
}

/** Разделитель дней в ленте. */
export function DaySeparator({ label, ts }: { label: string; ts: string }) {
  return (
    <div
      className="day-sep"
      role="separator"
      title={formatFullTime(ts)}
    >
      <span>{label}</span>
    </div>
  );
}
