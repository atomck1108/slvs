import { ext } from '../ext.ts';
import { ChatsSettings } from './ChatsManager.tsx';
import { useEffect, useState } from 'react';
import type { SettingsInfo } from '../../../shared/types.ts';
import { useApi, useProjectsTick } from '../api.ts';
import { useDesk } from '../desk.ts';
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

  if (!data) {
    return <div className="page-loading">{info.error ?? 'Загружаю настройки…'}</div>;
  }
  const apply = (next: SettingsInfo) => {
    setData(next);
    onProjectsChanged();
  };
  return (
    <div className="page settings-page">
      <header className="page-head">
        <div>
          <h1>Настройки</h1>
          <p className="muted small">
            Хранятся в панели ({data.storeFile}), а не в файле конфига. Меняются здесь и действуют сразу, без перезапуска
            S.L.V.S.; новые сессии берут новые настройки, уже открытые доживают со старыми.
          </p>
          {version && <p className="muted small">S.L.V.S. {version}</p>}
        </div>
      </header>
      {data.restartNeeded && (
        <div className="banner">Папка волта, корень репозиториев или удалённый доступ заработают после перезапуска S.L.V.S.</div>
      )}
      <nav
        className="settings-tabs"
        aria-label="Проекты"
      >
        {data.projects.map((p) => (
          <a
            key={p.id}
            href={`#/p/${p.id}/settings`}
            className={p.id === projectId ? 'active' : ''}
          >
            {p.name}
            {!p.running && <span className="muted"> · после перезапуска</span>}
          </a>
        ))}
        <a
          href="#/p/_new/settings"
          className={projectId === '_new' ? 'active' : ''}
        >
          + Новый проект
        </a>
        <a
          href="#/p/_setup/settings"
          className={projectId === '_setup' ? 'active' : ''}
        >
          Программы
        </a>
        <a
          href="#/p/_cliproxy/settings"
          className={projectId === '_cliproxy' ? 'active' : ''}
        >
          CLIProxy
        </a>
        <a
          href="#/p/_failover/settings"
          className={projectId === '_failover' ? 'active' : ''}
        >
          Переключение моделей
        </a>
        <a
          href="#/p/_spend/settings"
          className={projectId === '_spend' ? 'active' : ''}
        >
          Траты
        </a>
        <a
          href="#/p/_prices/settings"
          className={projectId === '_prices' ? 'active' : ''}
        >
          Цены моделей
        </a>
        <a
          href="#/p/_telegram/settings"
          className={projectId === '_telegram' ? 'active' : ''}
        >
          Telegram
        </a>
        <a
          href="#/p/_agents/settings"
          className={projectId === '_agents' ? 'active' : ''}
        >
          Внешние агенты
        </a>
        <a
          href="#/p/_disk/settings"
          className={projectId === '_disk' ? 'active' : ''}
        >
          Место на диске
        </a>
        <a
          href="#/p/_look/settings"
          className={projectId === '_look' ? 'active' : ''}
        >
          Вид
        </a>
        {extSections.map((s) => (
          <a
            key={s.id}
            href={`#/p/${s.id}/settings`}
            className={projectId === s.id ? 'active' : ''}
          >
            {s.label}
          </a>
        ))}
        <a
          href="#/p/_chats/settings"
          className={projectId === '_chats' ? 'active' : ''}
        >
          Чаты
        </a>
      </nav>
      {extSection ? (
        <extSection.Page />
      ) : projectId === '_chats' ? (
        <ChatsSettings projects={data.projects.map((p) => ({ id: p.id, name: p.name }))} />
      ) : projectId === '_look' ? (
        <ThemeCard
          theme={theme}
          onTheme={onTheme}
        />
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
          onReload={() => setTick((t) => t + 1)}
        />
      ) : (
        <div className="banner">Нет проекта «{projectId}».</div>
      )}
      {!extSection && projectId !== '_cliproxy' && projectId !== '_setup' && projectId !== '_prices' && projectId !== '_spend' && projectId !== '_telegram' && projectId !== '_agents' && projectId !== '_failover' && projectId !== '_disk' && projectId !== '_look' && (
        <AppSettings
          app={data.app}
          onSaved={apply}
        />
      )}
    </div>
  );
}
