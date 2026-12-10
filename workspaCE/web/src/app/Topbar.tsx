import { useEffect, useRef, useState, type ComponentProps, type ReactNode } from 'react';
import type { AppStatus, HarnessStatus, ProjectInfo, ProjectStatus, SourceStatus } from '../../../shared/types.ts';
import { brandHref } from '../brand.ts';
import { ProdMcpDot } from '../components/ProdMcp.tsx';
import { ProjectMcpButton } from '../components/ProjectMcp.tsx';
import { Icon } from '../components/Icon.tsx';
import { LimitsChip } from '../components/LimitsView.tsx';
import { ClaudeStopBadge } from '../components/ClaudeStop.tsx';
import { BusyCounter, ConnectionsMenu, PageSwitch } from '../components/TopbarStatus.tsx';
import { ApprovalsButton } from '../components/Approvals.tsx';
import { ProblemsCenter } from '../components/ProblemsCenter.tsx';
import { ProjectSwitch } from './ProjectSwitch.tsx';
import { workHref, type Route } from './route.ts';
import { t } from '../i18n/index.ts';

/** Шапка окна: знак S.L.V.S., проект, страницы проекта, источники, лимиты, телефон и кнопка Claude. */
export function Topbar({
  route,
  project,
  projects,
  isRedmine,
  selectedId,
  workKey,
  status,
  projectStatus,
  remote,
  limits,
  claudeOpen,
  boardTaskId,
  onClaude,
}: {
  route: Route;
  project: ProjectInfo | null;
  projects: ProjectInfo[] | null;
  isRedmine: boolean;
  selectedId: number | null;
  workKey: string | null;
  status: AppStatus | null;
  projectStatus: ProjectStatus | null;
  remote: boolean | undefined;
  limits: ComponentProps<typeof LimitsChip>['limits'];
  claudeOpen: boolean;
  boardTaskId: string | null;
  onClaude: () => void;
}) {
  // Страницы проекта — одна выпадашка в шапке: человек всегда в одной из них.
  const pid = route.project;
  const boardPage = project?.features.board ? [{ href: `#/p/${pid}/board`, label: t('setup.topbar.board'), active: route.page === 'board' }] : [];
  const projectPages = isRedmine
    ? [
        { href: selectedId ? `#/p/${pid}/tasks/${selectedId}` : `#/p/${pid}/tasks`, label: t('setup.topbar.tasks'), active: route.page === 'tasks' },
        { href: `#/p/${pid}/projects`, label: t('setup.topbar.projects'), active: route.page === 'projects' },
        { href: `#/p/${pid}/plan`, label: t('setup.topbar.plan'), active: route.page === 'plan' },
        ...boardPage,
      ]
    : [
        { href: workHref(pid, workKey), label: t('setup.topbar.tasks'), active: route.page === 'work' },
        ...boardPage,
        { href: `#/p/${pid}/repos`, label: t('setup.topbar.repos'), active: route.page === 'repos' },
      ];

  // Одна точка на кнопке «⋯»: красная, если хоть один источник с ошибкой.
  const sourceList: (SourceStatus | undefined)[] = isRedmine
    ? [status?.redmine, status?.obsidian, status?.git, status?.claude, status?.harness]
    : [...(projectStatus?.sources ?? []), status?.harness];
  // Не подключённое (`off`) — не ошибка: ни красной точки, ни «есть ошибки».
  const shown = sourceList.filter((x) => !x?.off);
  const sourcesState = shown.some((x) => x && !x.ok) ? 'bad' : shown.every((x) => x?.ok) ? 'ok' : 'unknown';
  const sourcesTitle = sourcesState === 'bad' ? t('setup.topbar.sourcesBad') : sourcesState === 'ok' ? t('setup.topbar.sourcesOk') : t('setup.topbar.sourcesChecking');
  const sourceDots = (
    <div className="sources">
      {!isRedmine &&
        (projectStatus?.sources ?? []).map((s) => (
          <SourceDot
            key={s.key}
            label={s.label}
            status={s}
          />
        ))}
      {isRedmine && (
        <>
      <SourceDot
        label="Redmine"
        status={status?.redmine}
      />
      <SourceDot
        label="Obsidian"
        status={status?.obsidian}
      />
      <SourceDot
        label="Git"
        status={status?.git}
      />
      <SourceDot
        label="Claude"
        status={status?.claude}
      />
        </>
      )}
      <ProdMcpDot projectId={route.project} />
      <ProjectMcpButton projectId={route.project} />
      <SourceDot
        label={t('setup.topbar.harness')}
        status={status ? harnessTooltip(status.harness) : undefined}
      />
    </div>
  );
  // Настройки проекта — отдельным значком рядом с «Подключениями», не в выпадашке.
  const settingsLink = (
    <a
      className={`icon-btn${route.page === 'settings' ? ' on' : ''}`}
      href={`#/p/${route.project}/settings`}
      title={t('setup.topbar.projectSettings')}
    >
      <Icon name="settings" />
    </a>
  );

  return (
    <header className="topbar">
      <a
        className="brand"
        href={brandHref((projects ?? []).map((p) => p.id))}
        title={t('setup.topbar.brand')}
      >
        <img className="brand-mark" src="/icon.svg" alt="" />
        <span className="brand-name">S.L.V.S.</span>
      </a>
      <ProjectSwitch
        projects={projects ?? []}
        current={route.project}
        remote={remote === true}
      />
      <PageSwitch
        pages={projectPages}
        other={route.page === 'settings' ? t('setup.topbar.settings') : route.page === 'limits' ? t('setup.topbar.limits') : route.page === 'remote' ? t('setup.topbar.phone') : undefined}
      />
      <div className="topbar-right">
        {/* На телефоне точки источников, fetch, обновление, лимиты, телефон и тема — в меню «⋯». */}
        <ProblemsCenter />
        <BusyCounter />
        <div className="tb-extra">
        <ConnectionsMenu
          state={sourcesState}
          title={sourcesTitle}
        >
          {sourceDots}
        </ConnectionsMenu>
        {settingsLink}
        </div>
        <ApprovalsButton />
        <ClaudeStopBadge />
        <div className="tb-extra">
        <LimitsChip limits={limits} />
        <a
          className={`icon-btn${route.page === 'remote' ? ' on' : ''}`}
          href="#/remote"
          title={remote ? t('setup.topbar.phoneThis') : t('setup.topbar.phonePair')}
        >
          <Icon name="phone" />
        </a>
        </div>
        <TopbarMore
          sources={sourceDots}
          sourcesState={sourcesState}
          sourcesTitle={sourcesTitle}
          limits={<LimitsChip limits={limits} />}
          remoteOn={route.page === 'remote'}
          settingsHref={`#/p/${route.project}/settings`}
          settingsOn={route.page === 'settings'}
        />
        <button
          className={`icon-btn${claudeOpen ? ' on' : ''}`}
          onClick={onClaude}
          title={claudeOpen ? t('setup.topbar.hideClaude') : route.page === 'work' && boardTaskId ? t('setup.topbar.showTaskChat') : t('setup.topbar.showClaude')}
        >
          <Icon name="claude" />
        </button>
      </div>
    </header>
  );
}

/** Меню «⋯» узкого экрана: второстепенные кнопки верхней панели. На ПК его кнопка скрыта. */
function TopbarMore({
  sources,
  sourcesState,
  sourcesTitle,
  limits,
  remoteOn,
  settingsHref,
  settingsOn,
}: {
  sources: ReactNode;
  sourcesState: 'ok' | 'bad' | 'unknown';
  sourcesTitle: string;
  limits: ReactNode;
  remoteOn: boolean;
  settingsHref: string;
  settingsOn: boolean;
}) {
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

  return (
    <div
      className="tb-more"
      ref={box}
    >
      <button
        className={`icon-btn tb-more-btn${open ? ' on' : ''}`}
        onClick={() => setOpen(!open)}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={t('setup.topbar.moreWith', { title: sourcesTitle })}
        title={t('setup.topbar.moreWith', { title: sourcesTitle })}
      >
        <span className="tb-more-dots">⋯</span>
        <span className={`tb-more-state ${sourcesState}`} />
      </button>
      {open && (
        <div
          className="tb-menu"
          role="menu"
          aria-label={t('setup.topbar.more')}
        >
          <div className="tb-menu-sources">{sources}</div>
          <div className="tb-menu-limits">
            <span className="muted">{t('setup.topbar.limits')}</span>
            {limits}
          </div>
          <a
            className={`tb-menu-item${remoteOn ? ' on' : ''}`}
            role="menuitem"
            href="#/remote"
          >
            <Icon name="phone" />
            {t('setup.topbar.phoneMenu')}
          </a>
          <a
            className={`tb-menu-item${settingsOn ? ' on' : ''}`}
            role="menuitem"
            href={settingsHref}
          >
            <Icon name="settings" />
            {t('setup.topbar.settings')}
          </a>
        </div>
      )}
    </div>
  );
}

/** Подсказка харнеса: кроме сводки — какие навыки и субагенты получит Claude. */
function harnessTooltip(harness: HarnessStatus): SourceStatus {
  const lines = [harness.message];
  if (harness.path) lines.push(harness.path);
  if (harness.skills.length) lines.push(t('setup.topbar.skills', { list: harness.skills.join(', ') }));
  if (harness.agents.length) lines.push(t('setup.topbar.agents', { list: harness.agents.join(', ') }));
  return { ok: harness.ok, message: lines.join('\n') };
}

function SourceDot({ label, status }: { label: string; status: SourceStatus | undefined }) {
  const state = !status ? 'unknown' : status.ok ? 'ok' : status.off ? 'off' : 'bad';
  return (
    <span
      className={`source ${state}`}
      title={status ? `${label}: ${status.message}` : t('setup.topbar.checking', { label })}
    >
      <span className="source-dot" />
      <span className="hide-md">{label}</span>
    </span>
  );
}
