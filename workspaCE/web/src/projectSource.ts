// Новый проект: id и название из имени папки или репозитория. Тесты: projectSource.test.ts.

export type ProjectSource = 'folder' | 'github' | 'gitlab';

const TRANSLIT: Record<string, string> = {
  а: 'a', б: 'b', в: 'v', г: 'g', д: 'd', е: 'e', ё: 'e', ж: 'zh', з: 'z', и: 'i', й: 'i', к: 'k', л: 'l', м: 'm', // i18n-ok: транслитерация кириллицы в id проекта
  н: 'n', о: 'o', п: 'p', р: 'r', с: 's', т: 't', у: 'u', ф: 'f', х: 'h', ц: 'c', ч: 'ch', ш: 'sh', щ: 'sh', ы: 'y', // i18n-ok: транслитерация кириллицы в id проекта
  э: 'e', ю: 'yu', я: 'ya', ь: '', ъ: '', // i18n-ok: транслитерация кириллицы в id проекта
};

/** id проекта: латиница, цифры и «-», до 40 знаков; кириллица транслитерируется, пустое не бывает. */
export function slug(s: string): string {
  const out = [...s.toLowerCase()]
    .map((c) => TRANSLIT[c] ?? c)
    .join('')
    .replace(/[^a-z0-9-]+/g, '-')
    .replace(/-{2,}/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40)
    .replace(/-+$/, '');
  return out || 'project';
}

/** Имя репозитория из ссылки (https, git@, ssh) или из пути к папке; пусто — ссылки ещё нет. */
export function nameFromSource(value: string): string {
  const v = value.trim().replace(/[/\\]+$/, '').replace(/\.git$/, '');
  if (!v) return '';
  const last = v.split(/[/\\:]/).pop() ?? '';
  return last.trim();
}

/** Папка для клона по умолчанию. */
export function defaultCloneDir(link: string): string {
  const name = nameFromSource(link);
  return name ? `~/Projects/${name}` : '';
}
