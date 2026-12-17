import { ext } from '../ext.ts';
import { ChatsSettings } from './ChatsManager.tsx';
import { useEffect, useRef, useState } from 'react';
import { useFadeOnChange } from '../fx.ts';
import type { SettingsInfo } from '../../../shared/types.ts';
import { useApi, useProjectsTick } from '../api.ts';
import { useDesk } from '../desk.ts';
import { t } from '../i18n/index.ts';
import { CliproxySettings } from './CliproxySettings.tsx';
import { ProjectForm } from './settings/ProjectForm.tsx';
import { CostSettingsCard } from './CostSettings.tsx';
import { SpendView } from './SpendView.tsx';
import { SelfProjectCard } from './SelfProject.tsx';
import { TelegramSettings } from './TelegramSettings.tsx';
import { ExternalAgentsCard } from './ExternalAgents.tsx';
import { DiskSettings } from './DiskSettings.tsx';
import { SetupSettings } from './SetupSettings.tsx';
import { EmbeddingSettings } from './EmbeddingSettings.tsx';
import { FailoverSettings } from './Failover.tsx';
import { NewProject } from './settings/NewProject.tsx';
import { AppSettings } from './settings/AppSettings.tsx';
import { ThemeCard, type Theme } from './settings/ThemeCard.tsx';
import { LanguageCard } from './settings/LanguageCard.tsx';
import { SettingsNav, allCards, loadTab } from './settings/SettingsNav.tsx';
import type { SettingsTab } from './settings/settingsCards.ts';
import { AboutSettings } from './AboutSettings.tsx';

export type { Theme } from './settings/ThemeCard.tsx';
export { Field, Toggle } from './settings/fields.tsx';

/**
 * «Настройки проекта»: всё, что раньше правили в `desk.config.json`, — папки, модель, git, автономия,
 * репозитории, Redmine (по желанию, свой адрес и ключ), MCP прода, доски, источники задач. Плюс новый
 * проект, удаление (только из настроек, файлы не трогаются) и общие настройки панели.
 * Сохраняется в хранилище панели (`DATA_DIR/projects.json`) и действует сразу: сервер собирает конфиг
 * заново (`projects-changed`). После перезапуска — только волт, корень репозиториев и удалённый доступ.
 */
export function SettingsView({
  projectId,
  onProjectsChanged,
  diskTick = 0,
  theme,
  onTheme,
}: {
  projectId: string;
  onProjectsChanged: () => void;
  diskTick?: number;
  theme: Theme;
  onTheme: (t: Theme) => void;
}) {
  const [tick, setTick] = useState(0);
  const [tab, setTab] = useState<SettingsTab>(loadTab);
  // Проекты поменялись в другой вкладке или куратором — страница перечитывается сама.
  const projectsTick = useProjectsTick();
  const info = useApi<SettingsInfo>('/api/settings/projects', tick + projectsTick);
  const [data, setData] = useState<SettingsInfo | null>(null);
  useEffect(() => {
    if (info.data) setData(info.data);
  }, [info.data]);
  const project = data?.projects.find((p) => p.id === projectId) ?? null;
  // Версия сборки из тегов vX.Y.Z (`/api/status` → `version`).
  const version = useDesk().status?.version;
  // Разделы сборки (`ext.settingsSections`): читаются при рендере — см. `../ext.ts`.
  const extSections = ext.settingsSections ?? [];
  const extSection = extSections.find((s) => s.id === projectId);

  // Открыли служебный раздел (ссылка из другого экрана) — показываем вкладку, где он лежит.
  const sectionTab = allCards(extSections).find((c) => c.section === projectId)?.tab;
  useEffect(() => {
    if (sectionTab) setTab(sectionTab);
  }, [sectionTab, projectId]);

  // Другая страница настроек — содержимое проявляется (fx.ts; только прозрачность: внутри есть position: fixed).
  const body = useRef<HTMLDivElement>(null);
  useFadeOnChange(body, projectId);

  if (!data) {
    return <div className="page-loading">{info.error ?? t('settings.view.loading')}</div>;
  }
  const apply = (next: SettingsInfo) => {
    setData(next);
    onProjectsChanged();
  };
  return (
    <div className="page settings-page">
      <header className="page-head">
        <div>
          <h1>{t('settings.view.title')}</h1>
          <p className="muted small">
            {t('settings.view.hint', { file: data.storeFile })}
          </p>
          {version && <p className="muted small">S.L.V.S. {version}</p>}
        </div>
      </header>
      {data.restartNeeded && (
        <div className="banner">{t('settings.view.restartNeeded')}</div>
      )}
      <SettingsNav
        projectId={projectId}
        projects={data.projects}
        extSections={extSections}
        tab={tab}
        onTab={setTab}
      />
      <div
        className="settings-body"
        ref={body}
      >
      {extSection ? (
        <extSection.Page />
      ) : projectId === '_about' ? (
        <AboutSettings />
      ) : projectId === '_chats' ? (
        <ChatsSettings projects={data.projects.map((p) => ({ id: p.id, name: p.name }))} />
      ) : projectId === '_look' ? (
        <>
          <LanguageCard />
          <ThemeCard
            theme={theme}
            onTheme={onTheme}
          />
        </>
      ) : projectId === '_disk' ? (
        <DiskSettings eventTick={diskTick} />
      ) : projectId === '_telegram' ? (
        <TelegramSettings />
      ) : projectId === '_agents' ? (
        <ExternalAgentsCard />
      ) : projectId === '_failover' ? (
        <FailoverSettings projects={data.projects.map((p) => ({ id: p.id, name: p.name }))} />
      ) : projectId === '_prices' ? (
        <CostSettingsCard />
      ) : projectId === '_spend' ? (
        <SpendView />
      ) : projectId === '_cliproxy' ? (
        <CliproxySettings />
      ) : projectId === '_setup' ? (
        <>
          <SetupSettings />
          <EmbeddingSettings />
        </>
      ) : projectId === '_new' ? (
        <>
          <SelfProjectCard
            info={data}
            onCreated={apply}
          />
          <NewProject onCreated={apply} />
        </>
      ) : project ? (
        <ProjectForm
          key={project.id}
          project={project}
          info={data}
          onSaved={apply}
          onReload={() => setTick((n) => n + 1)}
        />
      ) : (
        <div className="banner">{t('settings.view.noProject', { id: projectId })}</div>
      )}
      {!extSection && projectId !== '_cliproxy' && projectId !== '_setup' && projectId !== '_prices' && projectId !== '_spend' && projectId !== '_telegram' && projectId !== '_agents' && projectId !== '_failover' && projectId !== '_disk' && projectId !== '_look' && projectId !== '_about' && (
        <AppSettings
          app={data.app}
          onSaved={apply}
        />
      )}
      </div>
    </div>
  );
}
