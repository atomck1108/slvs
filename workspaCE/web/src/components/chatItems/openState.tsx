import { useCallback, useState, type ReactNode } from 'react';

/**
 * Раскрытые пользователем блоки ленты (группы инструментов, субагенты, вызовы, размышления).
 * Всё свёрнуто по умолчанию и само не раскрывается. Что пользователь раскрыл, остаётся раскрытым, даже
 * когда лента перестраивается от новых сообщений и блок монтируется заново. Хранится только в памяти
 * страницы, без localStorage и сервера: после перезагрузки страницы всё снова свёрнуто.
 */
const opened = new Set<string>();

export function useOpen(key: string): [boolean, () => void] {
  const [, rerender] = useState(0);
  const toggle = useCallback(() => {
    if (opened.has(key)) opened.delete(key);
    else opened.add(key);
    rerender((n) => n + 1);
  }, [key]);
  return [opened.has(key), toggle];
}

/** `<details>` ленты с тем же поведением: открытость — из [`useOpen`], а не из DOM. */
export function OpenDetails({ id, className, summary, children }: { id: string; className?: string; summary: ReactNode; children: ReactNode }) {
  const [open, toggle] = useOpen(id);
  return (
    <details
      className={className}
      open={open}
    >
      <summary
        onClick={(e) => {
          e.preventDefault();
          toggle();
        }}
      >
        {summary}
      </summary>
      {open && children}
    </details>
  );
}
