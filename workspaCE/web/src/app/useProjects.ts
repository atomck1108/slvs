import { useEffect } from 'react';
import type { ProjectInfo } from '../../../shared/types.ts';
import { useApi, useProjectsTick } from '../api.ts';
import { HOME, type Route } from './route.ts';

/** Список проектов и открытый проект адреса; адрес без проекта (или с чужим) — на первый проект. */
export function useProjects(route: Route) {
  const projectsTick = useProjectsTick();
  const projects = useApi<ProjectInfo[]>('/api/projects', projectsTick);
  const project = projects.data?.find((p) => p.id === route.project) ?? null;
  // Адрес без проекта (#/, #/tasks, последний проект стёрт или удалён) — проект с Redmine, а если его
  // нет (чистая установка) — первый проект. Совсем без проектов — страница «Нет проектов».
  const redmineProject = projects.data?.find((p) => p.kind === 'redmine') ?? null;
  const firstProject = redmineProject?.id ?? projects.data?.[0]?.id ?? null;
  // Названного в адресе проекта нет (стёрт, удалён или старая ссылка
  // на чистой установке) — тоже «пока не выбран»: первый проект или страница «Нет проектов».
  const unknownProject = Boolean(projects.data) && route.project !== HOME && !project;
  const homeRoute = route.project === HOME || unknownProject || (Boolean(projects.data) && !project && (route.page === 'remote' || route.page === 'limits'));
  const unresolved = homeRoute && Boolean(projects.data) && !project;
  // Страницы задач Redmine (задачи, проекты-репозитории, план) — у проекта с Redmine; у остальных — страница проекта.
  const isRedmine = project?.kind === 'redmine' && route.page !== 'work' && route.page !== 'repos';
  useEffect(() => {
    if (!project || route.project !== project.id) return;
    const redmine = project.kind === 'redmine';
    const redminePage = route.page === 'tasks' || route.page === 'projects' || route.page === 'plan';
    if (redminePage && !redmine) location.replace(`#/p/${encodeURIComponent(project.id)}`);
    if (redmine && route.page === 'work' && !route.key) location.replace(`#/p/${encodeURIComponent(project.id)}/tasks`);
  }, [route, project]);
  useEffect(() => {
    if (!unresolved || !firstProject) return;
    try {
      localStorage.setItem('desk.lastProject', firstProject);
    } catch {
      // без памяти о проекте
    }
    // Общие страницы остаются на месте, только с первым проектом; прежние адреса — на проект с Redmine.
    if (route.page === 'remote' || route.page === 'limits' || route.page === 'settings') {
      window.dispatchEvent(new HashChangeEvent('hashchange'));
      return;
    }
    const rest = location.hash.replace(/^#\/?/, '').split('?')[0];
    const legacy = /^(tasks|projects|plan)(\/|$)/.test(rest);
    location.replace(redmineProject && legacy ? `#/p/${encodeURIComponent(redmineProject.id)}/${rest}` : `#/p/${encodeURIComponent(firstProject)}`);
  }, [unresolved, firstProject, redmineProject, route.page]);
  return { projects, project, isRedmine };
}
