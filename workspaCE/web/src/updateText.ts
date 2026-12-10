import type { UpdateStatus } from '../../shared/types.ts';
import { plural } from './format.ts';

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
  const o = origin > 0 ? ` — ${plural(origin, 'изменение', 'изменения', 'изменений')}` : '';
  if (local > 0 && origin === 0) return `S.L.V.S.: есть локальные изменения — обновить? (${plural(local, 'коммит', 'коммита', 'коммитов')})`;
  if (local > 0) return `Вышла новая версия S.L.V.S.${o}; у вас свои правки (${plural(local, 'коммит', 'коммита', 'коммитов')}) — обновление пойдёт задачей со слиянием`;
  return `Вышла новая версия S.L.V.S.${o}`;
}

/** Строка о задаче обновления поверх своих правок. */
export function updateTaskLine(t: { number: number; state: 'running' | 'blocked' | 'merged' | 'cancelled'; reason?: string }): string {
  switch (t.state) {
    case 'running':
      return `Идёт задача обновления #${t.number}: слияние с вашими правками, потом проверки и ревью`;
    case 'blocked':
      return `Задача обновления #${t.number} ждёт${t.reason ? `: ${t.reason}` : ' — загляните в неё'}`;
    case 'merged':
      return `Обновление влито (задача #${t.number}) — осталось установить`;
    case 'cancelled':
      return `Задача обновления #${t.number} закрыта без слияния — стоит прежняя версия`;
  }
}
