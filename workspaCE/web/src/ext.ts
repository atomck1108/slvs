// Точки расширения интерфейса. Необязательный модуль `./private/index.tsx` подставляет свои части;
// без него (публичная сборка или `VITE_SLVS_PUBLIC=1`) каждая точка пуста и ничего не рисует.
// Модули, которые импортируют тесты (`*.test.ts` под tsx), этот файл не импортируют:
// `import.meta.glob` есть только у Vite.
import type { ComponentType, ReactNode } from 'react';
import type { BoardMark, ProjectSettings, RedmineIssue, SettingsInfo } from '../../shared/types.ts';
import type { AgentMemoryView, PlanStep } from './agentPlan.ts';
import type { RedmineDraft } from './components/RedmineDialogs.tsx';

export interface Ext {
  /** Шапка задачи Redmine: дополнение к строке «автор · обновлена …». */
  redmineIssueMeta?: (issue: RedmineIssue) => ReactNode;
  /** Страница задачи Redmine: кнопки перед «Статус и приоритет». */
  RedmineActions?: ComponentType<{ project: string; issue: number; onDone?: () => void }>;
  /** Черновик карточки Redmine своего вида: диалог или null — не свой. */
  redmineDraftDialog?: (p: { draft: RedmineDraft; onClose: () => void; onDone?: () => void }) => ReactNode;
  /** Настройки проекта: карточки после бюджета. */
  ProjectSettingsCards?: ComponentType<{ project: ProjectSettings; redmine: boolean; onSaved: (i: SettingsInfo) => void }>;
  /** План агента на странице задачи доски: строка под целью. */
  TaskPlanExtra?: ComponentType<{ projectId: string; taskId: string; view: AgentMemoryView; mark: BoardMark | null; onSaved: () => void }>;
  /** Пункт плана на странице задачи: дополнение после текста. */
  planStepExtra?: (step: PlanStep, list: 'done' | 'active') => ReactNode;
}

const mods: Record<string, { default?: Ext }> =
  import.meta.env.VITE_SLVS_PUBLIC === '1' ? {} : import.meta.glob<{ default?: Ext }>('./private/index.tsx', { eager: true });

export const ext: Ext = Object.values(mods)[0]?.default ?? {};
