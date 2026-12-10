/** План куратора и агентов доски (`desk-rs/crates/desk-server/src/board/memory.rs`): типы и
 * чистые помощники панели «План». */
import { t, tMap } from './i18n/index.ts';

export type StepStatus = 'doing' | 'todo' | 'waiting' | 'paused' | 'done' | 'dropped';

export interface PlanStep {
  id: number;
  text: string;
  status: StepStatus;
  why?: string;
  note?: string;
  doneAt?: string;
  waitingFor?: string;
  question?: string;
  answer?: string;
}

export interface Plan {
  goal: string;
  steps: PlanStep[];
  /** Сделанные пункты: убраны из плана и не занимают место под новые. */
  archive?: PlanStep[];
  nextId: number;
  updatedAt?: string | null;
  updatedBy?: string | null;
}

export interface AgentMemoryView {
  plan: Plan;
  line: string | null;
  cap: number;
  state: string;
  stateUpdatedAt?: string | null;
  stateUpdatedBy?: string | null;
  pendingHandoff: string[];
  lastHandoffAt?: string | null;
  handoffs: number;
  turnsSinceUpdate: number;
  checkpointAt?: string | null;
  checkpointError?: string | null;
  questions: { item: number; text: string; question?: string | null }[];
  context?: { tokens: number | null; window: number; percent: number | null; compactAt: number; compactions: number };
  autopilot?: { kind: 'active' | 'waiting' | 'paused' | 'stopped' | 'off' | 'idle'; text: string; paused: boolean; dayTurns: number; line: string | null };
  parts?: string[];
}

export const STATUS_MARK: Record<StepStatus, string> = { done: '✓', doing: '●', todo: '○', waiting: '⏳', paused: '⏸', dropped: '✗' };

export const STATUS_LABEL: Record<StepStatus, string> = tMap({
  doing: 'board.plan.status.doing',
  todo: 'board.plan.status.todo',
  waiting: 'board.plan.status.waiting',
  paused: 'board.plan.status.paused',
  done: 'board.plan.status.done',
  dropped: 'board.plan.status.dropped',
});

/** Пункт в работе (не сделан и не снят). */
export function isActive(s: PlanStep): boolean {
  return s.status !== 'done' && s.status !== 'dropped';
}

/** Пункт `index` на место `to`; вне списка — тот же массив. */
export function moveStep(steps: PlanStep[], index: number, to: number): PlanStep[] {
  if (index === to || index < 0 || to < 0 || index >= steps.length || to >= steps.length) return steps;
  const next = steps.slice();
  const [item] = next.splice(index, 1);
  next.splice(to, 0, item);
  return next;
}

/** Один «сейчас»: выбранный пункт становится текущим, прежний текущий — «дальше». */
export function setStatus(steps: PlanStep[], id: number, status: StepStatus): PlanStep[] {
  return steps.map((s) => {
    if (s.id === id) return { ...s, status };
    if (status === 'doing' && s.status === 'doing') return { ...s, status: 'todo' };
    return s;
  });
}

/** Новый пункт в конец (id выдаёт сервер, если 0). */
export function addStep(steps: PlanStep[], text: string): PlanStep[] {
  const t = text.trim();
  if (!t) return steps;
  const hasCurrent = steps.some((s) => s.status === 'doing');
  return [...steps, { id: 0, text: t, status: hasCurrent ? 'todo' : 'doing' }];
}

/** Чей план в `GET/POST /board/memory`: `?task=` — агент задачи, `?chat=` — обычный чат
 * (ассистент: задача Redmine, задача проекта или `general`), иначе куратор. */
export function memoryQuery(taskId?: string | null, chatKey?: string | null): string {
  if (taskId) return `?task=${encodeURIComponent(taskId)}`;
  if (chatKey) return `?chat=${encodeURIComponent(chatKey)}`;
  return '';
}

/** Ключ плана обычного чата по ключу задачи панели; `null` — чат доски (куратор, агент задачи). */
export function chatPlanKey(taskKey: string | null, boardMode: boolean): string | null {
  if (taskKey === null) return boardMode ? null : 'general';
  return taskKey.startsWith('board:') ? null : taskKey;
}

/** «контекст 38 % · сжатие при 50 %». */
export function contextLabel(c: AgentMemoryView['context']): string | null {
  if (!c || c.percent === null || c.percent === undefined) return null;
  return c.compactAt > 0 ? t('board.plan.contextCompact', { percent: c.percent, at: c.compactAt }) : t('board.plan.context', { percent: c.percent });
}

/** Строка свёрнутой панели: «План: 2/5 · …» или подсказка, что плана нет. */
export function planSummary(v: AgentMemoryView | null): string {
  if (!v) return t('board.plan.loading');
  if (v.line) return v.line;
  return t('board.plan.none');
}

/** Пунктов меньше стольких — план агента задачи в чате развёрнут сам. */
export const OPEN_BELOW = 5;

/** План агента задачи развёрнут по умолчанию: есть активные пункты, и их меньше `OPEN_BELOW`. */
export function openByDefault(v: AgentMemoryView | null | undefined): boolean {
  const n = v?.plan.steps.filter(isActive).length ?? 0;
  return n > 0 && n < OPEN_BELOW;
}

/** Ключ localStorage ручного «свернуть/развернуть» плана задачи. */
export function openKey(projectId: string, taskId: string): string {
  return `agent-plan-open:${projectId}:${taskId}`;
}

/** Ручной выбор владельца (`null` — не выбирал или хранилище недоступно). */
export function readOpen(key: string): boolean | null {
  try {
    const v = window.localStorage.getItem(key);
    return v === '1' ? true : v === '0' ? false : null;
  } catch {
    return null;
  }
}

export function writeOpen(key: string, open: boolean): void {
  try {
    window.localStorage.setItem(key, open ? '1' : '0');
  } catch {
    // хранилище недоступно — выбор живёт до перезагрузки
  }
}

/** План для чтения: сделанные (архив и ещё не убранные) и активные по порядку; снятые не видны. */
export function planRows(plan: Plan | null | undefined): { done: PlanStep[]; active: PlanStep[] } {
  if (!plan) return { done: [], active: [] };
  return {
    done: [...(plan.archive ?? []), ...plan.steps.filter((s) => s.status === 'done')],
    active: plan.steps.filter(isActive),
  };
}
