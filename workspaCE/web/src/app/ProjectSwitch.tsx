import { useEffect, useRef, useState } from 'react';
import type { ProjectInfo } from '../../../shared/types.ts';
import { switcherProjects } from '../brand.ts';
import { Icon } from '../components/Icon.tsx';
import { t } from '../i18n/index.ts';

/** Текущий проект — кнопка с названием; по нажатию список проектов, выбор переключает. */
export function ProjectSwitch({ projects, current, remote }: { projects: ProjectInfo[]; current: string; remote: boolean }) {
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
    document.addEventListener('pointerdown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  const active = projects.find((p) => p.id === current);
  // Проект с Redmine открывается на странице задач Redmine; остальные — на странице проекта.
  const href = (p: ProjectInfo) => (p.kind === 'redmine' ? `#/p/${p.id}/tasks` : `#/p/${p.id}`);
  const hint = (p: ProjectInfo) =>
    [
      p.features.redmine && 'Redmine',
      p.features.github && 'GitHub',
      p.features.board && t('setup.switch.board'),
      p.features.bugs && t('setup.switch.bugs'),
      p.features.repos ? t('setup.switch.repos', { n: p.features.repos }) : null,
    ]
      .filter(Boolean)
      .join(' · ');

  return (
    <div
      className="proj-switch"
      ref={box}
    >
      <button
        className={`proj-current${open ? ' open' : ''}`}
        onClick={() => setOpen(!open)}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={t('setup.switch.change')}
      >
        <span className="proj-name">{active?.name ?? (projects.length ? current : '…')}</span>
        <Icon
          name="chevronDown"
          size={14}
        />
      </button>
      {open && (
        <ul
          className="proj-menu"
          role="listbox"
          aria-label={t('setup.switch.projects')}
        >
          {switcherProjects(projects, { remote }).map((p) => (
            <li
              key={p.id}
              role="option"
              aria-selected={p.id === current}
            >
              <a
                href={href(p)}
                className={p.id === current ? 'active' : ''}
                onClick={() => setOpen(false)}
              >
                <span className="proj-item-name">
                  {p.name}
                  {p.id === current && (
                    <Icon
                      name="check"
                      size={14}
                    />
                  )}
                </span>
                <span className="proj-item-hint">{hint(p)}</span>
              </a>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
