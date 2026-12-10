import { t } from '../../i18n/index.ts';

export function str(value: unknown): string {
  return typeof value === 'string' ? value : value === undefined || value === null ? '' : JSON.stringify(value);
}

export function obj(input: unknown): Record<string, unknown> {
  return input && typeof input === 'object' ? (input as Record<string, unknown>) : {};
}

/** Одна строка о вызове инструмента: «git status», «client/src/app.tsx». */
export function toolSummary(name: string, input: unknown, short: (p: string) => string): string {
  const i = obj(input);
  switch (name) {
    case 'Bash':
    case 'PowerShell':
      return str(i.command);
    case 'Read':
    case 'Write':
    case 'Edit':
    case 'NotebookEdit':
      return short(str(i.file_path ?? i.notebook_path));
    case 'Glob':
      return str(i.pattern);
    case 'Grep':
      return `${str(i.pattern)}${i.path ? `  ${t('chat.toolText.in')} ${short(str(i.path))}` : ''}`;
    case 'WebFetch':
      return str(i.url);
    case 'WebSearch':
      return str(i.query);
    case 'Agent':
    case 'Task':
      return str(i.description);
    case 'TodoWrite':
      return Array.isArray(i.todos) ? t('chat.toolText.todos', { n: i.todos.length }) : '';
    case 'Skill':
      return str(i.skill);
    default:
      if (name === 'mcp__web__web_search') return str(i.query);
      if (name === 'mcp__web__fetch_url') return str(i.url);
      if (name.startsWith('mcp__redmine')) return `${str(i.method || 'get').toUpperCase()} ${str(i.path)}`;
      return str(Object.values(i).find((v) => typeof v === 'string') ?? '');
  }
}

export function toolLabel(name: string): string {
  if (name.startsWith('mcp__')) {
    const [, server, tool] = name.split('__');
    return `${server} · ${tool}`;
  }
  return name;
}

export function clipLines(text: string, max = 60): string {
  const lines = text.split('\n');
  return lines.length > max ? `${lines.slice(0, max).join('\n')}\n${t('chat.toolText.moreLines', { n: lines.length - max })}` : text;
}
