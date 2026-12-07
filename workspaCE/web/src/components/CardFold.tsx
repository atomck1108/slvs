import type { ReactNode } from 'react';

/**
 * Карточка, которая по умолчанию свёрнута до заголовка: длинные списки («Отчёт за сутки»,
 * «Переключения») не раздувают соседние карточки сетки. Раскрывается нативным `<details>`.
 */
export function CardFold({
  title,
  hint,
  defaultOpen = false,
  className = '',
  children,
}: {
  title: ReactNode;
  /** Короткая серая подсказка справа от заголовка (видна и в свёрнутом виде). */
  hint?: ReactNode;
  defaultOpen?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <details
      className={`card card-fold ${className}`.trim()}
      open={defaultOpen}
    >
      <summary className="card-title card-fold-sum">
        <span>{title}</span>
        {hint != null && hint !== '' && <span className="muted small card-fold-hint">{hint}</span>}
      </summary>
      {children}
    </details>
  );
}
