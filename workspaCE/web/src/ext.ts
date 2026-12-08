// Точки расширения интерфейса. Необязательный модуль `./private/index.tsx` подставляет свои части;
// без него (публичная сборка или `VITE_SLVS_PUBLIC=1`) каждая точка пуста и ничего не рисует.
// Модули, которые импортируют тесты (`*.test.ts` под tsx), этот файл не импортируют:
// `import.meta.glob` есть только у Vite.
// Точки читать при рендере, не при загрузке модуля: `./private` импортирует общие компоненты, и пока
// он грузится, `ext` ещё не задан (`const X = ext.Y` на верхнем уровне даст undefined).
import type { ComponentType, ReactNode } from 'react';
import type { BoardMark, ChatItem, ProjectSettings, RedmineIssue, SettingsInfo } from '../../shared/types.ts';
import type { AgentMemoryView, PlanStep } from './agentPlan.ts';
import type { RedmineDraft } from './components/RedmineDialogs.tsx';
import type { ReplyTextFilter } from './components/chatItems/replyText.ts';

/** Что знает чат панели для [`Ext.useChatExtras`]. */
export interface ChatExtrasInput {
  /** Открыт чат куратора проекта. */
  curatorChat: boolean;
  /** Вкладка куратора, сессия не выбрана. */
  curatorPage: boolean;
  narrow: boolean;
  visible: boolean;
  projectId: string;
  session: string | null;
  items: readonly ChatItem[];
  tasks: { id: string; working: boolean; number?: number; title?: string }[] | undefined;
  /** Отправить текст сообщением владельца; `false` — не ушло. */
  onText: (text: string) => Promise<boolean>;
}

/** Дополнения чата от сборки. */
export interface ChatExtras {
  /** Класс обёртки ленты; нет — обёртка не влияет на раскладку. */
  hostClass?: string;
  /** Над лентой, внутри обёртки. */
  dock?: ReactNode;
  /** Кнопка у поля ввода. */
  composerButton?: ReactNode;
  /** Текст ответов в ленте. */
  replyText?: ReplyTextFilter | null;
}

/** Раздел настроек от сборки: [`Ext.settingsSections`]. */
export interface SettingsSection {
  /** Служебный id раздела, начинается с `_` — иначе адрес примут за проект. */
  id: `_${string}`;
  label: string;
  Page: ComponentType;
}

export interface Ext {
  /** Шапка задачи Redmine: дополнение к строке «автор · обновлена …». */
  redmineIssueMeta?: (issue: RedmineIssue) => ReactNode;
  /** Страница задачи Redmine: кнопки перед «Статус и приоритет». */
  RedmineActions?: ComponentType<{ project: string; issue: number; onDone?: () => void }>;
  /** Диалог «Статус и приоритет»: свои поля; `onChange` — что добавить в тело запроса. */
  RedmineStatusFields?: ComponentType<{ draft?: RedmineDraft | null; onChange: (fields: Record<string, unknown>) => void }>;
  /** Черновик карточки Redmine своего вида: диалог или null — не свой. */
  redmineDraftDialog?: (p: { draft: RedmineDraft; onClose: () => void; onDone?: () => void }) => ReactNode;
  /** Настройки проекта: карточки после бюджета. */
  ProjectSettingsCards?: ComponentType<{ project: ProjectSettings; redmine: boolean; onSaved: (i: SettingsInfo) => void }>;
  /** План агента на странице задачи доски: строка под целью. */
  TaskPlanExtra?: ComponentType<{ projectId: string; taskId: string; view: AgentMemoryView; mark: BoardMark | null; onSaved: () => void }>;
  /** Пункт плана на странице задачи: дополнение после текста. */
  planStepExtra?: (step: PlanStep, list: 'done' | 'active') => ReactNode;
  /** Чат панели (хук, зовётся на каждом рендере панели). */
  useChatExtras?: (p: ChatExtrasInput) => ChatExtras;
  /** Свои разделы настроек (вкладки после «Вид»): `id` с подчёркиванием (`#/p/<id>/settings`), подпись и страница. */
  settingsSections?: SettingsSection[];
  /** Страница не панели (отдельное окно сборки): её корень; null — обычная панель. */
  pageRoot?: () => ComponentType | null;
}

const mods: Record<string, { default?: Ext }> =
  import.meta.env.VITE_SLVS_PUBLIC === '1' ? {} : import.meta.glob<{ default?: Ext }>('./private/index.tsx', { eager: true });

export const ext: Ext = Object.values(mods)[0]?.default ?? {};
