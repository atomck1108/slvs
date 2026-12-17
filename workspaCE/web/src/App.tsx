import { useCallback, useEffect, useMemo, useRef, type CSSProperties } from 'react';
import type { AgtxTask, AppStatus, ProjectStatus, RepoInfo, SessionState, TaskSummary, WorkTask } from '../../shared/types.ts';
import { useApi, useLocalStorage } from './api.ts';
import { headerChatAction } from './taskChat.ts';
import { ChatReader } from './components/ChatsManager.tsx';
import { ClaudePanel } from './components/ClaudePanel.tsx';
import { PairScreen } from './components/RemoteView.tsx';
import type { Theme } from './components/SettingsView.tsx';
import { useLimits } from './components/LimitsView.tsx';
import { useSessionFromHash } from './components/Approvals.tsx';
import { UpdateBanner } from './components/UpdateBanner.tsx';
import { DiskBanner } from './components/DiskSettings.tsx';
import { SetupBanner } from './components/SetupSettings.tsx';
import { workTaskRefLabel } from './components/WorkTaskList.tsx';
import { DeskContext, LinkContext, type DeskContextValue, type LinkContextValue } from './desk.ts';
import { clip, useHashRoute } from './app/route.ts';
import { usePairing } from './app/usePairing.ts';
import { useProjects } from './app/useProjects.ts';
import { useDeskTicks } from './app/useDeskTicks.ts';
import { useDraftSweep } from './app/useDraftSweep.ts';
import { useOwnerPresence } from './app/useOwnerPresence.ts';
import { usePhoneHistory } from './app/usePhoneHistory.ts';
import { useClaudeWidth } from './app/useClaudeWidth.ts';
import { useToasts } from './app/useToasts.ts';
import { useChatRouting } from './app/useChatRouting.ts';
import { Topbar } from './app/Topbar.tsx';
import { Pages } from './app/Pages.tsx';
import { shouldOpenWizard, WIZARD_HASH, type OnboardingState } from './onboardingText.ts';
import { t, useLang } from './i18n/index.ts';

/** Префикс заголовка чата задачи, который ставит сервер. */
const TASK_TITLE_PREFIX = /^(Задача|Task) · /; // i18n-ok: prefix of the server chat title

export function App() {
  // Смена языка перерисовывает всё окно (компоненты под memo подписаны сами).
  useLang();
  const route = useHashRoute();
  const routeRef = useRef(route);
  routeRef.current = route;
  useEffect(() => {
    try {
      if (route.page !== 'remote' && route.page !== 'limits' && !route.project.startsWith('_')) localStorage.setItem('desk.lastProject', route.project);
    } catch {
      // без памяти о проекте
    }
  }, [route]);

  const { client, pairError, setPairError, setPairTick } = usePairing();
  const { projects, project, isRedmine } = useProjects(route);
  const { tick, setTick, sessionsTick, usageTick, setUsageTick, updateTick, updateManualTick, diskTick } = useDeskTicks(routeRef);
  useDraftSweep();
  useOwnerPresence();

  const status = useApi<AppStatus>('/api/status');
  // Мастер первого запуска: на чистом профиле открывается сам, один раз за загрузку страницы.
  const onboarding = useApi<OnboardingState>('/api/onboarding');
  const wizardChecked = useRef(false);
  useEffect(() => {
    if (wizardChecked.current || !onboarding.data) return;
    if (client.data?.remote && !client.data.device) return;
    wizardChecked.current = true;
    if (shouldOpenWizard(onboarding.data)) location.replace(WIZARD_HASH);
  }, [onboarding.data, client.data]);
  const onboardingDone = useCallback(() => void onboarding.reload(true), [onboarding.reload]);
  const tasks = useApi<{ tasks: TaskSummary[]; redmineError: string | null }>(isRedmine ? '/api/tasks' : null, tick);
  const repos = useApi<RepoInfo[]>(isRedmine ? '/api/repos' : null, tick);
  // Задачи своей доски без Redmine — в списке «Задачи» проекта с Redmine (иначе их там не найти).
  const redmineBoard = useApi<{ tasks: AgtxTask[] }>(isRedmine && route.page === 'tasks' && project?.features.board ? `/api/p/${route.project}/board` : null, tick);
  const workTasks = useApi<{ tasks: WorkTask[]; errors: string[] }>(isRedmine || !project ? null : `/api/p/${route.project}/tasks`, tick);
  const projectStatus = useApi<ProjectStatus>(isRedmine || !project ? null : `/api/p/${route.project}/status`, tick);
  const limits = useLimits(sessionsTick);

  const [theme, setTheme] = useLocalStorage<Theme>('desk.theme', 'system');
  useEffect(() => {
    if (theme === 'system') document.documentElement.removeAttribute('data-theme');
    else document.documentElement.dataset.theme = theme;
  }, [theme]);

  // На телефоне Claude закрывает весь экран — по умолчанию он скрыт; ширина окна запоминается отдельно.
  const narrow = typeof window !== 'undefined' && window.innerWidth <= 860;
  const [claudeOpen, setClaudeOpen] = useLocalStorage(narrow ? 'desk.claudeOpen.mobile' : 'desk.claudeOpen', !narrow);
  // Стабильный обработчик: ClaudePanel под memo и не перерисовывается с каждым рендером App.
  const closeClaude = useCallback(() => setClaudeOpen(false), [setClaudeOpen]);
  const nav = usePhoneHistory(narrow, setClaudeOpen);
  const { goHash, backFromChat } = nav;
  const onBoardPage = route.page === 'board';
  const { claudeWidth, startResize, resetWidth } = useClaudeWidth(onBoardPage);
  const { toasts, notify } = useToasts();
  const chat = useChatRouting({ route, routeRef, narrow, claudeOpen, setClaudeOpen, nav, notify, projects: projects.data });
  const { finished, setFinished, chatPlace, askClaude, openSession, showChat, goCurator, continueFinished, openChatFor, openStoredChat, openTaskLink } = chat;

  const repoMap = useMemo(() => new Map((repos.data ?? []).map((r) => [r.name, r])), [repos.data]);
  const vaultName = status.data?.obsidian.vault ?? 'S.L.V.S.';
  // Имена репозиториев меняются редко, а сами данные — с каждой перезагрузкой.
  const repoKey = [...repoMap.keys()].join('\n');
  const links: LinkContextValue = useMemo(
    () => ({ vaultName, repoNames: new Set(repoKey ? repoKey.split('\n') : []), boardProject: route.project, openTaskChat: openTaskLink }),
    [vaultName, repoKey, route.project, openTaskLink],
  );
  const context: DeskContextValue = useMemo(
    () => ({
      status: status.data,
      repos: repoMap,
      repoNames: links.repoNames,
      vaultName,
      notify,
      askClaude,
      openSession,
      openTaskChat: openChatFor,
      openStoredChat,
      reloadStatus: () => void status.reload(),
    }),
    [status.data, status.reload, repoMap, links, vaultName, notify, askClaude, openSession, openChatFor, openStoredChat],
  );

  // «Повторить» на ошибке загрузки задач: всё заново без кэша.
  const refreshAll = async () => {
    await (isRedmine ? tasks.reload(true) : workTasks.reload(true));
    setTick((t) => t + 1);
    void status.reload();
    void projects.reload();
  };

  const taskList = tasks.data?.tasks ?? null;
  const selectedId = route.page === 'tasks' ? route.taskId : null;
  const selectedTask = selectedId ? (taskList?.find((t) => t.id === selectedId) ?? null) : null;
  const workKey = route.page === 'work' ? route.key : null;
  const workTask = workKey ? (workTasks.data?.tasks.find((t) => t.key === workKey) ?? null) : null;

  // Claude всегда в рамках открытого проекта: своя папка, свои задачи, свои сессии.
  const pageChat = isRedmine
    ? {
        taskKey: selectedId ? String(selectedId) : null,
        taskLabel: selectedId ? clip(`#${selectedId}${selectedTask ? ` · ${selectedTask.title}` : ''}`) : null,
        cwd: status.data?.claude.cwd ?? null,
      }
    : {
        taskKey: workKey,
        taskLabel: workKey ? (workTask ? clip(`${workTaskRefLabel(workTask)} ${workTask.title}`.trim()) : workKey) : null,
        cwd: project?.claudeCwd ?? null,
      };
  // Чат поверх страницы (кнопка «Чат», карточка, «Куратор»): свой ключ и подпись.
  const claude = chatPlace
    ? {
        ...pageChat,
        taskKey: chatPlace.key,
        taskLabel: chatPlace.key === null ? null : chatPlace.label,
      }
    : pageChat;
  const hasSelection = Boolean(selectedId || workKey);
  const mainPage =
    route.page === 'tasks' || route.page === 'work'
      ? 'tasks'
      : route.page === 'board' || route.page === 'repos' || route.page === 'remote' || route.page === 'limits' || route.page === 'settings'
        ? 'projects'
        : route.page;
  const onCoordinator = (session: SessionState) => openSession(session.id);
  useSessionFromHash((id) => onCoordinator({ id } as SessionState));
  // Иконка Claude в шапке: на странице задачи своей доски — чат этой задачи (тот же серверный
  // маршрут, что у кнопки «Чат» в карточке), иначе — прежний чат проекта; открытая панель скрывается.
  const boardTaskId = route.page === 'work' ? (workTask?.board?.id ?? null) : null;
  const openClaudeFromHeader = () => {
    const what = headerChatAction(claudeOpen, route.page, boardTaskId);
    if (what.kind === 'hide') {
      setClaudeOpen(false);
      return;
    }
    // Чат задачи откроет openChatFor (своя запись истории на телефоне), остальное — чат места.
    if (what.kind !== 'task' || !narrow) setClaudeOpen(true);
    if (what.kind === 'task') openChatFor({ project: route.project, board: what.taskId, label: claude.taskLabel });
  };

  if (client.data?.remote && !client.data.device) {
    return (
      <DeskContext.Provider value={context}>
        <PairScreen
          error={pairError}
          onPaired={() => {
            setPairError(null);
            setPairTick((t) => t + 1);
          }}
        />
      </DeskContext.Provider>
    );
  }

  return (
    <DeskContext.Provider value={context}>
      <LinkContext.Provider value={links}>
      <div className="app">
        {finished && (
          <ChatReader
            key={finished.stored.sdkSessionId}
            chat={{ ...finished.stored, title: `#${finished.number} · ${finished.stored.title.replace(TASK_TITLE_PREFIX, '')}` }}
            onClose={() => setFinished(null)}
            actions={(close) => (
              <button
                className="btn"
                title={t('chat.app.continueTitle')}
                onClick={() => {
                  close();
                  continueFinished(finished);
                }}
              >
                {t('chat.app.continue')}
              </button>
            )}
            onCurator={
              projects.data?.find((p) => p.id === finished.project)?.features.board && finished.project === route.project
                ? () => {
                    setFinished(null);
                    void goCurator(null);
                  }
                : undefined
            }
          />
        )}
        <Topbar
          route={route}
          project={project}
          projects={projects.data}
          isRedmine={isRedmine}
          selectedId={selectedId}
          workKey={workKey}
          status={status.data}
          projectStatus={projectStatus.data}
          remote={client.data?.remote}
          limits={limits.data}
          claudeOpen={claudeOpen}
          boardTaskId={boardTaskId}
          onClaude={openClaudeFromHeader}
        />

        <div className="update-slot">
          {client.data && (
            <UpdateBanner
              eventTick={updateTick}
              manualTick={updateManualTick}
              notify={notify}
              remote={client.data.remote}
              projectId={route.project}
            />
          )}
          <DiskBanner eventTick={diskTick} />
          <SetupBanner />
        </div>

        <main
          className={`main page-${mainPage}${claudeOpen ? '' : ' no-claude'}${hasSelection ? ' has-selection' : ''}`}
          style={{ '--claude-w': `${claudeWidth}px` } as CSSProperties}
        >
          <Pages
            route={route}
            project={project}
            projects={projects}
            isRedmine={isRedmine}
            tasks={tasks}
            repos={repos}
            redmineBoard={redmineBoard}
            workTasks={workTasks}
            limits={limits}
            client={client.data}
            tick={tick}
            usageTick={usageTick}
            diskTick={diskTick}
            theme={theme}
            onTheme={setTheme}
            selectedId={selectedId}
            workKey={workKey}
            goHash={goHash}
            showChat={showChat}
            openChatFor={openChatFor}
            onRetry={() => void refreshAll()}
            onCoordinator={onCoordinator}
            onOnboardingDone={onboardingDone}
            onLimitsRefresh={() => {
              void limits.reload(true);
              setUsageTick((t) => t + 1);
            }}
          />

          <aside className={`col claude-col${claudeOpen ? ' open' : ''}`}>
            <div
              className="claude-resize"
              role="separator"
              aria-orientation="vertical"
              title={t('chat.app.resizeTitle')}
              onPointerDown={startResize}
              onDoubleClick={resetWidth}
            />
            <ClaudePanel
              key={`${route.project}:${claude.taskKey ?? 'general'}`}
              projectId={route.project}
              taskKey={claude.taskKey}
              onCurator={project?.features.board ? goCurator : undefined}
              taskLabel={claude.taskLabel}
              cwd={claude.cwd}
              focusSessionId={chat.focusSession}
              onFocusUsed={chat.clearFocus}
              request={chat.request}
              onRequestDone={chat.requestDone}
              sessionsTick={sessionsTick}
              usageTick={usageTick}
              onClose={narrow ? backFromChat : closeClaude}
              visible={claudeOpen}
            />
          </aside>
        </main>

        <div
          className="toasts"
          aria-live="polite"
        >
          {toasts.map((t) => (
            <div
              key={t.id}
              className={`toast ${t.tone}${t.leaving ? ' leaving' : ''}`}
            >
              {t.text}
            </div>
          ))}
        </div>
      </div>
      </LinkContext.Provider>
    </DeskContext.Provider>
  );
}
