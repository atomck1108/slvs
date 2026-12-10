import type { UpdateStatus } from '../../shared/types.ts';
import { t } from './i18n/index.ts';

/** Готовая сборка (DMG, установщик Windows, пакет Arch, Scoop, Homebrew), а не клон исходников. */
export function isRelease(s: Pick<UpdateStatus, 'kind'>): boolean {
  return !!s.kind && s.kind !== 'source';
}

/** Коммит — первые 7 знаков; версия готовой сборки («0.1.12») — целиком. */
export function shortRef(ref: string): string {
  return ref.includes('.') ? ref : ref.slice(0, 7);
}

/** Ключ «Позже»: новое в origin и HEAD клона. */
export function updateKey(s: Pick<UpdateStatus, 'latest' | 'head'>): string {
  return s.head ? `${s.latest}:${s.head}` : s.latest;
}

/** Заголовок плашки: новое в origin, локальные изменения (слияния доски в клон) или то и другое. */
export function updateTitle(origin: number, local: number): string {
  const origin_ = origin > 0 ? t('setup.update.originPart', { changes: t('setup.update.changes', { n: origin }) }) : '';
  const commits = t('setup.update.commits', { n: local });
  if (local > 0 && origin === 0) return t('setup.update.localOnly', { commits });
  if (local > 0) return t('setup.update.newWithLocal', { origin: origin_, commits });
  return t('setup.update.new', { origin: origin_ });
}

/** Строка о задаче обновления поверх своих правок. */
export function updateTaskLine(task: { number: number; state: 'running' | 'blocked' | 'merged' | 'cancelled'; reason?: string }): string {
  const n = task.number;
  switch (task.state) {
    case 'running':
      return t('setup.update.task.running', { n });
    case 'blocked':
      return task.reason ? t('setup.update.task.blockedReason', { n, reason: task.reason }) : t('setup.update.task.blocked', { n });
    case 'merged':
      return t('setup.update.task.merged', { n });
    case 'cancelled':
      return t('setup.update.task.cancelled', { n });
  }
}
