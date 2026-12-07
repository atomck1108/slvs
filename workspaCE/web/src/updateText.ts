import type { UpdateStatus } from '../../shared/types.ts';
import { plural } from './format.ts';

/** Ключ «Позже»: новое в origin и HEAD клона. */
export function updateKey(s: Pick<UpdateStatus, 'latest' | 'head'>): string {
  return s.head ? `${s.latest}:${s.head}` : s.latest;
}

/** Заголовок плашки: новое в origin, локальные изменения (слияния доски в клон) или то и другое. */
export function updateTitle(origin: number, local: number): string {
  const o = origin > 0 ? ` — ${plural(origin, 'изменение', 'изменения', 'изменений')}` : '';
  if (local > 0 && origin === 0) return `S.L.V.S.: есть локальные изменения — обновить? (${plural(local, 'коммит', 'коммита', 'коммитов')})`;
  if (local > 0) return `Вышла новая версия S.L.V.S.${o} в origin; локальные изменения, не установлены: ${plural(local, 'коммит', 'коммита', 'коммитов')}`;
  return `Вышла новая версия S.L.V.S.${o}`;
}
