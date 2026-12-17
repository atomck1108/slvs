import { useMemo, useRef, useState } from 'react';
import { useFadeOnChange } from '../../fx.ts';
import type { SettingsSection } from '../../ext.ts';
import { t, useLang } from '../../i18n/index.ts';
import {
  buildGroup,
  SETTINGS_CARDS,
  TAB_TITLES,
  filterCards,
  groupCards,
  type SettingsCardInfo,
  type SettingsTab,
} from './settingsCards.ts';

const TAB_KEY = 'slvs.settings.tab';
const CLOSED_KEY = 'slvs.settings.closedGroups';

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function write(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // без памяти: выбор не переживёт перезагрузку
  }
}

export function loadTab(): SettingsTab {
  return read(TAB_KEY) === 'advanced' ? 'advanced' : 'basic';
}

function loadClosed(): string[] {
  try {
    const v: unknown = JSON.parse(read(CLOSED_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

/** Все карточки: таблица плюс разделы сборки — в своей группе. */
export function allCards(extSections: SettingsSection[]): SettingsCardInfo[] {
  return [
    ...SETTINGS_CARDS,
    ...extSections.map((s): SettingsCardInfo => ({ id: `ext${s.id}`, title: s.label, tab: 'advanced', group: buildGroup(), keywords: s.label, section: s.id })),
  ];
}

/**
 * Верх Настроек: поиск, вкладки «Основное»/«Расширенное», карточки-ссылки (в «Расширенном» — по группам).
 * Поиск идёт по обеим вкладкам сразу и показывает совпавшие карточки списком.
 */
export function SettingsNav({
  projectId,
  projects,
  extSections,
  tab,
  onTab,
}: {
  projectId: string;
  projects: { id: string; name: string; running: boolean }[];
  extSections: SettingsSection[];
  tab: SettingsTab;
  onTab: (t: SettingsTab) => void;
}) {
  useLang();
  const [query, setQuery] = useState('');
  const [closed, setClosed] = useState<string[]>(loadClosed);
  const cards = useMemo(() => allCards(extSections), [extSections]);
  const firstProject = projects[0]?.id ?? '';
  const isProject = (id: string) => id === 'project' || !id.startsWith('_');
  const href = (c: SettingsCardInfo) => `#/p/${c.section === 'project' ? (isProject(projectId) && projectId !== '_new' ? projectId : firstProject) : c.section}/settings`;
  const active = (c: SettingsCardInfo) => (c.section === 'project' ? isProject(projectId) : c.section === projectId);

  const link = (c: SettingsCardInfo, withGroup = false) => (
    <a
      key={c.id}
      href={href(c)}
      className={active(c) ? 'active' : ''}
    >
      {c.title}
      {withGroup && <span className="muted"> · {TAB_TITLES[c.tab]}{c.group ? ` / ${c.group}` : ''}</span>}
    </a>
  );
  const pick = (next: SettingsTab) => {
    write(TAB_KEY, next);
    onTab(next);
  };
  const toggle = (g: string, open: boolean) => {
    const next = open ? closed.filter((x) => x !== g) : [...closed, g];
    setClosed(next);
    write(CLOSED_KEY, JSON.stringify(next));
  };

  // Другая вкладка («Основные» / «Дополнительно») — список разделов проявляется.
  const list = useRef<HTMLDivElement>(null);
  useFadeOnChange(list, tab);
  const searching = query.trim() !== '';
  const found = searching ? filterCards(cards, query) : [];
  return (
    <>
      <input
        type="search"
        className="settings-search"
        placeholder={t('settings.nav.search')}
        aria-label={t('settings.nav.search')}
        value={query}
        onChange={(e) => setQuery(e.target.value)}
      />
      {searching ? (
        found.length === 0 ? (
          <p className="muted small">{t('settings.nav.nothing')}</p>
        ) : (
          <nav
            className="settings-tabs"
            aria-label={t('settings.nav.found')}
          >
            {found.map((c) => link(c, true))}
          </nav>
        )
      ) : (
        <>
          <div
            className="settings-tabs"
            role="tablist"
          >
            {(['basic', 'advanced'] as const).map((id) => (
              <a
                key={id}
                role="tab"
                aria-selected={id === tab}
                href="#"
                className={id === tab ? 'active' : ''}
                onClick={(e) => {
                  e.preventDefault();
                  pick(id);
                }}
              >
                {TAB_TITLES[id]}
              </a>
            ))}
          </div>
          <div ref={list}>
          {tab === 'basic' ? (
            <nav
              className="settings-tabs"
              aria-label={TAB_TITLES.basic}
            >
              {projects.map((p) => (
                <a
                  key={p.id}
                  href={`#/p/${p.id}/settings`}
                  className={p.id === projectId ? 'active' : ''}
                >
                  {p.name}
                  {!p.running && <span className="muted"> · {t('settings.nav.afterRestart')}</span>}
                </a>
              ))}
              <a
                href="#/p/_new/settings"
                className={projectId === '_new' ? 'active' : ''}
              >
                {t('settings.nav.newProject')}
              </a>
              {cards.filter((c) => c.tab === 'basic' && c.section !== 'project').map((c) => link(c))}
            </nav>
          ) : (
            groupCards(cards.filter((c) => c.tab === 'advanced')).map(({ group, cards: list }) => (
              <details
                key={group}
                className="settings-group"
                open={!closed.includes(group)}
                onToggle={(e) => {
                  const open = (e.currentTarget as HTMLDetailsElement).open;
                  if (open === closed.includes(group)) toggle(group, open);
                }}
              >
                <summary>{group}</summary>
                <nav className="settings-tabs">{list.map((c) => link(c))}</nav>
              </details>
            ))
          )}
          </div>
        </>
      )}
    </>
  );
}
