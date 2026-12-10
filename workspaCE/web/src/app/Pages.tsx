import type { AgtxTask, ClientInfo, ProjectInfo, RepoInfo, SessionState, TaskSummary, WorkTask } from '../../../shared/types.ts';
import type { useApi } from '../api.ts';
import { BoardView } from '../components/BoardView.tsx';
import { PlanView } from '../components/PlanView.tsx';
import { RemoteView } from '../components/RemoteView.tsx';
import { SettingsView, type Theme } from '../components/SettingsView.tsx';
import { LimitsView, type useLimits } from '../components/LimitsView.tsx';
import { Onboarding } from '../components/Onboarding.tsx';
import { EMPTY, WIZARD_HASH, WIZARD_SECTION } from '../onboardingText.ts';
import { ProjectsView } from '../components/ProjectsView.tsx';
import { TaskDetailView } from '../components/TaskDetail.tsx';
import { TaskList } from '../components/TaskList.tsx';
import { WorkRepos } from '../components/WorkRepos.tsx';
import { WorkTaskDetailView } from '../components/WorkTaskDetail.tsx';
import { WorkTaskList } from '../components/WorkTaskList.tsx';
import type { TaskChatTarget } from '../desk.ts';
import { Overview, WorkOverview } from './Overview.tsx';
import { clip, HOME, workHref, type Route } from './route.ts';
import { t } from '../i18n/index.ts';

type Api<T> = ReturnType<typeof useApi<T>>;

/** Страница открытого адреса — колонки слева от панели Claude. */
export function Pages({
  route,
  project,
  projects,
  isRedmine,
  tasks,
  repos,
  redmineBoard,
  workTasks,
  limits,
  client,
  tick,
  usageTick,
  diskTick,
  theme,
  onTheme,
  selectedId,
  workKey,
  goHash,
  showChat,
  openChatFor,
  onRetry,
  onCoordinator,
  onLimitsRefresh,
  onOnboardingDone,
}: {
  route: Route;
  project: ProjectInfo | null;
  projects: Api<ProjectInfo[]>;
  isRedmine: boolean;
  tasks: Api<{ tasks: TaskSummary[]; redmineError: string | null }>;
  repos: Api<RepoInfo[]>;
  redmineBoard: Api<{ tasks: AgtxTask[] }>;
  workTasks: Api<{ tasks: WorkTask[]; errors: string[] }>;
  limits: ReturnType<typeof useLimits>;
  client: ClientInfo | null;
  tick: number;
  usageTick: number;
  diskTick: number;
  theme: Theme;
  onTheme: (theme: Theme) => void;
  selectedId: number | null;
  workKey: string | null;
  goHash: (hash: string) => void;
  showChat: (c: { project: string; key: string | null; page?: boolean }) => void;
  openChatFor: (t: TaskChatTarget) => void;
  onRetry: () => void;
  onCoordinator: (session: SessionState) => void;
  onLimitsRefresh: () => void;
  /** Мастер первого запуска пройден или пропущен. */
  onOnboardingDone: () => void;
}) {
  const taskList = tasks.data?.tasks ?? null;
  return (
    <>
      {route.page === 'tasks' && (
        <>
          <aside className="col list-col">
            <TaskList
              project={route.project}
              tasks={taskList}
              loading={tasks.loading}
              error={tasks.error}
              redmineError={tasks.data?.redmineError ?? null}
              onRetry={onRetry}
              selectedId={selectedId}
              onSelect={(id) => {
                // Строка задачи: её страница и её чат справа (один на задачу).
                goHash(`#/p/${route.project}/tasks/${id}`);
                showChat({ project: route.project, key: null, page: true });
              }}
              boardTasks={redmineBoard.data?.tasks ?? null}
              onOpenBoardTask={(t) => openChatFor({ project: route.project, board: t.id, label: `#${t.number ?? ''} · ${clip(t.title)}` })}
            />
          </aside>
          <section className="col detail-col">
            {selectedId ? (
              <TaskDetailView
                key={selectedId}
                project={route.project}
                taskId={selectedId}
                tick={tick}
                onBack={() => {
                  location.hash = `#/p/${route.project}/tasks`;
                }}
              />
            ) : (
              <Overview
                project={route.project}
                tasks={taskList}
              />
            )}
          </section>
        </>
      )}
      {route.page === 'projects' && (
        <section className="col detail-col wide">
          <ProjectsView
            repos={repos.data}
            tasks={taskList ?? []}
            focus={route.focus}
            loading={repos.loading}
            onFetched={() => void repos.reload(true)}
          />
        </section>
      )}
      {route.page === 'plan' && (
        <section className="col detail-col wide">
          <PlanView tick={tick} />
        </section>
      )}

      {route.page === 'work' && project && (
        <>
          <aside className="col list-col">
            <WorkTaskList
              projectId={project.id}
              tasks={workTasks.data?.tasks ?? null}
              loading={workTasks.loading}
              error={workTasks.error}
              errors={workTasks.data?.errors ?? []}
              selectedKey={workKey}
              onSelect={(key) => {
                goHash(workHref(project.id, key));
                showChat({ project: project.id, key: null, page: true });
              }}
            />
          </aside>
          <section className="col detail-col">
            {workKey ? (
              <WorkTaskDetailView
                key={workKey}
                project={project}
                taskKey={workKey}
                tick={tick}
                onBack={() => {
                  location.hash = workHref(project.id);
                }}
              />
            ) : (
              <WorkOverview
                project={project}
                tasks={workTasks.data?.tasks ?? null}
              />
            )}
          </section>
        </>
      )}
      {route.page === 'board' && project && (
        <section className="col detail-col wide">
          <BoardView
            project={project}
            onCurator={() => showChat({ project: project.id, key: null, page: true })}
            tick={tick}
            agentId={route.agent}
            onCoordinator={onCoordinator}
          />
        </section>
      )}
      {route.page === 'repos' && project && (
        <section className="col detail-col wide">
          <WorkRepos
            project={project}
            tick={tick}
          />
        </section>
      )}
      {route.page === 'limits' && (
        <section className="col detail-col wide">
          <LimitsView
            usageTick={usageTick}
            projects={projects.data ?? []}
            limits={limits.data}
            loading={limits.loading}
            onRefresh={onLimitsRefresh}
          />
        </section>
      )}
      {route.page === 'remote' && (
        <section className="col detail-col wide">
          <RemoteView client={client} />
        </section>
      )}
      {route.page === 'settings' && route.section === WIZARD_SECTION && (
        <section className="col detail-col wide">
          <Onboarding
            projects={projects.data ?? []}
            currentProject={route.project}
            onProjectsChanged={() => void projects.reload()}
            onDone={onOnboardingDone}
            showChat={showChat}
          />
        </section>
      )}
      {route.page === 'settings' && route.section !== WIZARD_SECTION && (
        <section className="col detail-col wide">
          <SettingsView
            projectId={route.section ?? route.project}
            onProjectsChanged={() => void projects.reload()}
            diskTick={diskTick}
            theme={theme}
            onTheme={onTheme}
          />
        </section>
      )}
      {!isRedmine && !project && route.page !== 'remote' && route.page !== 'limits' && route.page !== 'settings' && (
        <section className="col detail-col wide">
          {projects.data && !projects.data.length && !projects.error ? (
            <div className="page-empty">
              <p>{EMPTY.noProjects}</p>
              <div className="settings-inline">
                <a
                  className="btn primary"
                  href="#/p/_new/settings"
                >
                  {EMPTY.addProject}
                </a>
                <a
                  className="btn ghost"
                  href={WIZARD_HASH}
                >
                  {EMPTY.openWizard}
                </a>
              </div>
            </div>
          ) : (
            <div className="page-loading">{projects.error ?? (projects.loading ? t('setup.pages.loadingProjects') : route.project === HOME ? t('setup.pages.noProjects') : t('setup.pages.noProject', { id: route.project }))}</div>
          )}
        </section>
      )}
    </>
  );
}
