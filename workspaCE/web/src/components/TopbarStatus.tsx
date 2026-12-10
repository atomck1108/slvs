import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { BusyStatus } from '../../../shared/types.ts';
import { useApi, useDeskEvents } from '../api.ts';
import { busyTitle } from '../busyText.ts';
import { useVisibleInterval } from '../useVisibleInterval.ts';
import { Icon } from './Icon.tsx';
import { t } from '../i18n/index.ts';

/** Закрытие выпадашки по клику мимо, Escape и смене страницы. */
export function usePopover() {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (box.current && !box.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    const close = () => setOpen(false);
    document.addEventListener('pointerdown', onDown);
    document.addEventListener('keydown', onKey);
    window.addEventListener('hashchange', close);
    return () => {
      document.removeEventListener('pointerdown', onDown);
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('hashchange', close);
    };
  }, [open]);
  return { open, setOpen, box };
}

/**
 * Счётчик в шапке: сколько агентов и кураторов сейчас обрабатывают ход — нагрузка на панель в моменте.
 * Берётся из живых сессий сервера (`/api/claude/busy`), к моделям не ходит; обновляется по событиям и раз в 4 с.
 */
export function BusyCounter() {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'sessions-changed') setTick((t) => t + 1);
  });
  useVisibleInterval(() => setTick((x) => x + 1), 4000);
  const busy = useApi<BusyStatus>('/api/claude/busy', tick).data;
  const { open, setOpen, box } = usePopover();
  const title = busyTitle(busy);
  const n = busy?.total ?? 0;
  return (
    <div
      className="tb-pop"
      ref={box}
    >
      <button
        type="button"
        className={`busy-chip${n ? ' on' : ''}`}
        title={title}
        aria-label={title}
        onClick={() => setOpen(!open)}
      >
        <Icon name="gauge" />
        <span>{busy ? n : '–'}</span>
      </button>
      {open && (
        <div
          className="tb-pop-menu busy-menu"
          role="dialog"
          aria-label={t('setup.status.busy')}
        >
          {title.split('\n').map((line, i) => (
            <div
              key={i}
              className={i ? 'busy-line' : 'busy-head'}
            >
              {line}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export interface PageLink {
  href: string;
  label: string;
  active: boolean;
}

/** Страницы проекта (Задачи, Доска, Репозитории…) свёрнуты в выпадашку: человек в одной из них, в шапке — только она. */
/** `other` — подпись, когда открыта общая страница вне проекта (Настройки, Лимиты, Телефон). */
export function PageSwitch({ pages, other }: { pages: PageLink[]; other?: string }) {
  const { open, setOpen, box } = usePopover();
  const current = pages.find((p) => p.active);
  return (
    <div
      className="proj-switch page-switch"
      ref={box}
    >
      <button
        type="button"
        className={`proj-current${open ? ' open' : ''}`}
        onClick={() => setOpen(!open)}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={t('setup.status.pageTitle')}
      >
        <span className="proj-name">{current?.label ?? other ?? t('setup.status.sections')}</span>
        <Icon
          name="chevronDown"
          size={14}
        />
      </button>
      {open && (
        <ul
          className="proj-menu page-menu"
          role="listbox"
          aria-label={t('setup.status.pages')}
        >
          {pages.map((p) => (
            <li
              key={p.href}
              role="option"
              aria-selected={p.active}
            >
              <a
                href={p.href}
                className={p.active ? 'active' : ''}
                onClick={() => setOpen(false)}
              >
                <span className="proj-item-name">
                  {p.label}
                  {p.active && (
                    <Icon
                      name="check"
                      size={14}
                    />
                  )}
                </span>
              </a>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Подключения проекта (Git, доска, Claude, MCP, харнес) свёрнуты в выпадашку: в шапке — одна точка общего состояния. */
export function ConnectionsMenu({ state, title, children }: { state: 'ok' | 'bad' | 'unknown'; title: string; children: ReactNode }) {
  const { open, setOpen, box } = usePopover();
  return (
    <div
      className="tb-pop"
      ref={box}
    >
      <button
        type="button"
        className={`source source-btn conn-btn ${state}${open ? ' open' : ''}`}
        title={t('setup.status.connectionsWith', { title })}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <span className="source-dot" />
        <span>{t('setup.status.connections')}</span>
        <Icon name="chevronDown" />
      </button>
      {open && (
        <div
          className="tb-pop-menu conn-menu"
          role="dialog"
          aria-label={t('setup.status.connections')}
        >
          {children}
        </div>
      )}
    </div>
  );
}
