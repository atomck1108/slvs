// Черновики чатов задач доски уходят вместе с задачей: Done, удалена или отменена (`chatDrafts.ts`).
// Сверка со списком задач доски — при открытии страницы и по событиям доски любого проекта, где есть
// черновик задачи: чат задачи для этого открывать не нужно.
import { useEffect, useRef } from 'react';
import type { BoardState } from '../../../shared/types.ts';
import { api, useDeskEvents } from '../api.ts';
import { draftIds, dropDraft, parseDraftId, staleBoardDrafts } from '../chatDrafts.ts';

/** Пачку событий доски сводим в одну сверку, мс. */
const SWEEP_MS = 1500;

/** Проекты, где есть черновики чатов задач доски (все или только `only`). */
function boardDraftProjects(only?: string): string[] {
  const out = new Set<string>();
  for (const id of draftIds()) {
    const { project, key } = parseDraftId(id);
    if (key?.startsWith('board:') && (!only || project === only)) out.add(project);
  }
  return [...out];
}

async function sweep(project: string): Promise<void> {
  const st = await api<BoardState>(`/api/p/${encodeURIComponent(project)}/board`).catch(() => null);
  // Доска не прочиталась или agtx ещё не знает проект — список задач неполный, ничего не трогаем.
  if (!st || st.error || !Array.isArray(st.tasks) || (st.engine !== 'native' && !st.registered)) return;
  for (const id of staleBoardDrafts(draftIds(), project, st.tasks)) void dropDraft(id, true);
}

export function useDraftSweep(): void {
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const later = (project: string) => {
    clearTimeout(timers.current.get(project));
    timers.current.set(
      project,
      setTimeout(() => {
        timers.current.delete(project);
        void sweep(project);
      }, SWEEP_MS),
    );
  };
  useEffect(() => {
    for (const p of boardDraftProjects()) void sweep(p);
    const t = timers.current;
    return () => t.forEach((x) => clearTimeout(x));
  }, []);
  useDeskEvents((e) => {
    const project = e.type === 'board-changed' || e.type === 'board-pulse' ? e.project : e.type === 'tasks-changed' && e.source === 'board' ? e.project : undefined;
    if (!project) return;
    for (const p of boardDraftProjects(project)) later(p);
  });
}
