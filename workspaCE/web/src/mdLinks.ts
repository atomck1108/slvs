// Ссылки в markdown чата — чистые функции (тест: boardColumns.test.ts).

/** Применяет fn к тексту вне блоков кода и инлайн-кода. */
export function outsideCode(md: string, fn: (text: string) => string): string {
  return md
    .split(/(\x60{3}[\s\S]*?\x60{3}|\x60[^\x60\n]*\x60)/g)
    .map((part, i) => (i % 2 === 1 ? part : fn(part)))
    .join('');
}

/**
 * «#12» — ссылка на задачу доски проекта (номер до 4 цифр: пятизначные — номера Redmine,
 * их не трогаем; «#fff» и «#123abc» — не номера, «[#12](…)» — уже ссылка).
 */
export function taskLinks(md: string, project: string | undefined): string {
  if (!project) return md;
  return outsideCode(md, (text) =>
    text.replace(/(^|[\s(«"',;:])#(\d{1,4})(?![\w\]])/g, (_m, pre: string, n: string) => `${pre}[#${n}](#/p/${encodeURIComponent(project)}/board?task=${n})`),
  );
}
