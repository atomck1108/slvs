import type { ChatItem } from '../../shared/types.ts';
import { sharedMedia } from './sharedMedia.ts';
import { t, tMap, type Key } from './i18n/index.ts';
import { isSubagentCall, parentOf } from './subagents.ts';

/**
 * Краткие подписи вызовов инструментов для ленты чата (как в Claude Desktop):
 * «Прочитан файл app.tsx» вместо сырого ввода, а подряд идущие вызовы — одной строкой
 * «Выполнено 4 команды, прочитано 2 файла». Чистые функции: тесты — `toolBrief.test.ts`.
 */

export type ToolItem = Extract<ChatItem, { kind: 'tool' }>;

/** Род действия: по нему считается заголовок группы. `plan` в заголовок не идёт (это прогресс, а не работа). */
export type ToolCategory = 'command' | 'read' | 'edit' | 'create' | 'search' | 'web' | 'agent' | 'board' | 'mcp' | 'plan' | 'other';

export interface ToolBrief {
  text: string;
  category: ToolCategory;
}

function str(value: unknown): string {
  return typeof value === 'string' ? value : value === undefined || value === null ? '' : JSON.stringify(value);
}

function obj(input: unknown): Record<string, unknown> {
  return input && typeof input === 'object' ? (input as Record<string, unknown>) : {};
}

/** Обрезать по символам (не по UTF-16: кириллица и эмодзи не рвутся), с «…». */
export function clip(text: string, max: number): string {
  const one = text.replace(/\s+/g, ' ').trim();
  const chars = Array.from(one);
  return chars.length > max ? `${chars.slice(0, max - 1).join('').trimEnd()}…` : one;
}

/** Имя файла из пути: и `/`, и `\`. */
export function basename(path: string): string {
  const p = path.replace(/\\/g, '/').replace(/\/+$/, '');
  return p.slice(p.lastIndexOf('/') + 1) || p;
}

function hostOf(url: string): string {
  try {
    return new URL(url).host || url;
  } catch {
    return clip(url, 40);
  }
}

const quote = (s: string, max = 40) => `«${clip(s, max)}»`;

/** Пролог, не говорящий, что делает команда: `cd …`, `VAR=…`, `set -e`, `export …`, `source …`. */
const NOISE = /^(cd|pushd|popd|set|export|source|\.|true|:)(\s|$)|^[A-Za-z_][A-Za-z0-9_]*=\S*$/;

/** «git status» из `cd /x && R=/y; git status --short | head`: первая содержательная часть команды. */
export function commandGist(command: string, max = 48): string {
  const line =
    command
      .split('\n')
      .map((l) => l.trim())
      .find((l) => l && !l.startsWith('#')) ?? '';
  const parts = line
    .split(/\s*(?:&&|\|\||;|\|)\s*/)
    .map((p) => p.trim().replace(/^(?:[A-Za-z_][A-Za-z0-9_]*=(?:"[^"]*"|'[^']*'|\S*)\s+)+/, ''))
    .filter(Boolean);
  const gist = parts.find((p) => !NOISE.test(p)) ?? parts[parts.length - 1] ?? line;
  return clip(gist, max);
}

const TASK_STATUS: Record<string, string> = tMap({
  pending: 'chat.brief.taskStatus.pending',
  in_progress: 'chat.brief.taskStatus.inProgress',
  completed: 'chat.brief.taskStatus.completed',
  deleted: 'chat.brief.taskStatus.deleted',
});

function taskRef(i: Record<string, unknown>): string {
  const id = str(i.task_id ?? i.taskId ?? i.id ?? i.to);
  return id ? ` ${/^\d+$/.test(id) ? `#${id}` : id}` : '';
}

/** Результат MCP — JSON-текст; достаём поле, если есть. */
function resultField(result: string | null, key: string): string {
  if (!result) return '';
  try {
    const v = obj(JSON.parse(result))[key];
    return v === undefined || v === null ? '' : str(v);
  } catch {
    return '';
  }
}

const MOVE: Record<string, string> = tMap({
  planning: 'chat.brief.move.planning',
  running: 'chat.brief.move.running',
  review: 'chat.brief.move.review',
  done: 'chat.brief.move.done',
  backlog: 'chat.brief.move.backlog',
  research: 'chat.brief.move.research',
  resume: 'chat.brief.move.resume',
  escalate_to_user: 'chat.brief.move.escalate',
});

/** Наши доски: `mcp__slvs__…` (S.L.V.S.) и `mcp__agtx__…`. */
function boardBrief(tool: string, i: Record<string, unknown>, result: string | null): string | null {
  const ref = taskRef(i);
  switch (tool) {
    case 'create_task': {
      const n = resultField(result, 'number');
      const title = str(i.title);
      return n ? t('chat.brief.board.created', { ref: ` #${n}${title ? ` ${quote(title, 32)}` : ''}` }) : t('chat.brief.board.created', { ref: title ? ` ${quote(title)}` : '' });
    }
    case 'list_tasks':
      return t('chat.brief.board.listTasks');
    case 'get_task':
      return t('chat.brief.board.getTask', { ref });
    case 'move_task': {
      const a = str(i.action).replace(/^move_to_|^move_/, '');
      return t('chat.brief.board.move', { ref, to: MOVE[a] ?? a });
    }
    case 'start_task':
      return t('chat.brief.board.start', { ref });
    case 'send_to_task':
      return t('chat.brief.board.message', { ref });
    case 'read_task_output':
    case 'read_pane_content':
      return t('chat.brief.board.readOutput', { ref });
    case 'set_priority':
      return t('chat.brief.board.priority', { ref, level: str(i.level) });
    case 'freeze_task':
      return i.frozen === false ? t('chat.brief.board.unfrozen', { ref }) : t('chat.brief.board.frozen', { ref });
    case 'delete_task':
      return t('chat.brief.board.deleted', { ref });
    case 'cancel_task':
      return t('chat.brief.board.cancelled', { ref });
    case 'allow_talk':
      return t('chat.brief.board.allowTalk');
    case 'answer_permission':
      return t('chat.brief.board.answerPermission');
    case 'get_notifications':
      return t('chat.brief.board.notifications');
    case 'report':
      return t('chat.brief.board.report');
    case 'show_image': {
      const f = str(i.path);
      return f ? t('chat.brief.board.showImageNamed', { name: basename(f) }) : t('chat.brief.board.showImage');
    }
    case 'share_file': {
      const f = str(i.path);
      return f ? t('chat.brief.board.shareFileNamed', { name: basename(f) }) : t('chat.brief.board.shareFile');
    }
    case 'ask_curator':
      return t('chat.brief.board.askCurator');
    case 'list_peers':
      return t('chat.brief.board.listPeers');
    case 'message_peer':
      return t('chat.brief.board.message', { ref });
    case 'wait_for_board_change':
      return t('chat.brief.board.waiting');
    case 'list_projects':
      return t('chat.brief.board.listProjects');
    case 'get_transition_status':
      return t('chat.brief.board.transition', { ref });
    default:
      return null;
  }
}

/** MCP «web» панели: `web_search` и `fetch_url` (desk-server `web_mcp/`). */
function webBrief(tool: string, i: Record<string, unknown>, result: string | null): string | null {
  if (tool === 'web_search') {
    const q = str(i.query);
    // Первая строка ответа: «Поиск «…» — 8 результатов (Brave Search)».
    const m = result?.match(/^Поиск «.*» — (\d+) результат\S* \(([^)]+)\)/); // i18n-ok: server text of the web MCP
    const head = q ? t('chat.brief.webSearchQ', { q: quote(q) }) : t('chat.brief.webSearch');
    return m ? `${head} — ${t('chat.brief.results', { n: Number(m[1]) })}` : head;
  }
  if (tool === 'fetch_url') {
    const u = str(i.url);
    return u ? t('chat.brief.pageOpenedHost', { host: hostOf(u) }) : t('chat.brief.pageOpened');
  }
  return null;
}

const words = (s: string) => s.replace(/[_-]+/g, ' ').trim();

/** Человеческая подпись одного вызова. */
export function toolBrief(name: string, input: unknown, result: string | null = null): ToolBrief {
  const i = obj(input);
  switch (name) {
    case 'Bash':
    case 'PowerShell': {
      const d = str(i.description).trim();
      if (d) return { text: clip(d, 80), category: 'command' };
      const c = str(i.command);
      return { text: c ? t('chat.brief.commandGist', { gist: commandGist(c) }) : t('chat.brief.command'), category: 'command' };
    }
    case 'BashOutput':
    case 'TaskOutput':
      return { text: t('chat.brief.bgOutput'), category: 'command' };
    case 'KillShell':
    case 'KillBash':
    case 'TaskStop':
      return { text: t('chat.brief.bgStopped'), category: 'command' };
    case 'Read': {
      const f = str(i.file_path);
      return { text: f ? t('chat.brief.readFileNamed', { name: basename(f) }) : t('chat.brief.readFile'), category: 'read' };
    }
    case 'Edit':
    case 'MultiEdit': {
      const f = str(i.file_path);
      return { text: f ? t('chat.brief.editedNamed', { name: basename(f) }) : t('chat.brief.editedFile'), category: 'edit' };
    }
    case 'NotebookEdit': {
      const f = str(i.notebook_path);
      return { text: f ? t('chat.brief.editedNamed', { name: basename(f) }) : t('chat.brief.editedNotebook'), category: 'edit' };
    }
    case 'Write': {
      const f = str(i.file_path);
      return { text: f ? t('chat.brief.createdNamed', { name: basename(f) }) : t('chat.brief.createdFile'), category: 'create' };
    }
    case 'Grep': {
      const p = str(i.pattern);
      const where = i.path ? ` ${t('chat.brief.inPath', { name: basename(str(i.path)) })}` : '';
      return { text: p ? `${t('chat.brief.search', { q: quote(p) })}${where}` : t('chat.brief.searchBare'), category: 'search' };
    }
    case 'Glob': {
      const p = str(i.pattern);
      return { text: p ? t('chat.brief.fileSearchQ', { q: quote(p) }) : t('chat.brief.fileSearch'), category: 'search' };
    }
    case 'WebFetch': {
      const u = str(i.url);
      return { text: u ? t('chat.brief.openedHost', { host: hostOf(u) }) : t('chat.brief.pageOpened'), category: 'web' };
    }
    case 'WebSearch': {
      const q = str(i.query);
      return { text: q ? t('chat.brief.webSearchQ', { q: quote(q) }) : t('chat.brief.webSearch'), category: 'web' };
    }
    case 'Task':
    case 'Agent': {
      const d = str(i.description) || str(i.subagent_type);
      return { text: d ? t('chat.brief.subagentNamed', { d: clip(d, 60) }) : t('chat.subagent.default'), category: 'agent' };
    }
    case 'Skill':
      return { text: t('chat.brief.skill', { name: str(i.skill) || '…' }), category: 'other' };
    case 'TodoWrite': {
      const todos = Array.isArray(i.todos) ? (i.todos as unknown[]).map(obj) : [];
      const done = todos.filter((t) => t.status === 'completed').length;
      return { text: todos.length ? t('chat.brief.planUpdatedCount', { done, total: todos.length }) : t('chat.brief.planUpdated'), category: 'plan' };
    }
    case 'TaskCreate': {
      const s = str(i.subject ?? i.title);
      return { text: s ? t('chat.brief.planAdd', { s: clip(s, 60) }) : t('chat.brief.planAdded'), category: 'plan' };
    }
    case 'TaskUpdate': {
      const st = TASK_STATUS[str(i.status)];
      return { text: st ? t('chat.brief.planItemStatus', { ref: taskRef(i), status: st }) : t('chat.brief.planItemUpdated', { ref: taskRef(i) }), category: 'plan' };
    }
    case 'TaskList':
    case 'TaskGet':
      return { text: t('chat.brief.planViewed'), category: 'plan' };
    case 'ExitPlanMode':
      return { text: t('chat.brief.planProposed'), category: 'other' };
    case 'AskUserQuestion':
      return { text: t('chat.brief.askUser'), category: 'other' };
    case 'ToolSearch':
      return { text: t('chat.brief.toolsLoaded'), category: 'other' };
  }
  if (name.startsWith('mcp__')) {
    const [, server = '', ...rest] = name.split('__');
    const tool = rest.join('__');
    if (server === 'slvs' || server === 'agtx') {
      const b = boardBrief(tool, i, result);
      if (b) return { text: b, category: 'board' };
      return { text: t('chat.brief.boardGeneric', { tool: words(tool) }), category: 'board' };
    }
    if (server === 'web') {
      const b = webBrief(tool, i, result);
      if (b) return { text: b, category: 'web' };
    }
    if (server.startsWith('redmine')) {
      return { text: `Redmine: ${str(i.method || 'get').toUpperCase()} ${clip(str(i.path), 50)}`.trimEnd(), category: 'mcp' };
    }
    return { text: `${server}: ${words(tool)}`, category: 'mcp' };
  }
  const first = Object.values(i).find((v) => typeof v === 'string');
  return { text: first ? `${name}: ${clip(first as string, 50)}` : name, category: 'other' };
}

/** Форма слова по числу: 1 команда, 2 команды, 5 команд. */
export function plural(n: number, one: string, few: string, many: string): string {
  const m10 = n % 10;
  const m100 = n % 100;
  if (m10 === 1 && m100 !== 11) return one;
  if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return few;
  return many;
}

/** [глагол при 1, глагол при прочих, существительное 1/2/5]. */
const PHRASE: Record<Exclude<ToolCategory, 'plan'>, Key> = {
  command: 'chat.brief.phrase.command',
  read: 'chat.brief.phrase.read',
  edit: 'chat.brief.phrase.edit',
  create: 'chat.brief.phrase.create',
  search: 'chat.brief.phrase.search',
  web: 'chat.brief.phrase.web',
  agent: 'chat.brief.phrase.agent',
  board: 'chat.brief.phrase.board',
  mcp: 'chat.brief.phrase.mcp',
  other: 'chat.brief.phrase.other',
};
const ORDER = Object.keys(PHRASE) as (keyof typeof PHRASE)[];

function phrase(cat: keyof typeof PHRASE, n: number): string {
  return t(PHRASE[cat], { n });
}

const capital = (s: string) => (s ? s[0].toUpperCase() + s.slice(1) : s);

/**
 * Заголовок группы. Вызовы субагентов (`parentId`) в счёт не идут — их покрывает «запущен субагент».
 * Один вызов — его собственная подпись; одни обновления плана — подпись последнего.
 */
export function groupHeadline(tools: ToolItem[]): string {
  const top = tools.filter((t) => !t.parentId);
  const briefs = (top.length ? top : tools).map((t) => toolBrief(t.name, t.input, t.result));
  const work = briefs.filter((b) => b.category !== 'plan');
  if (work.length === 0) return briefs[briefs.length - 1]?.text ?? '';
  if (work.length === 1) return work[0].text;
  const counts = new Map<keyof typeof PHRASE, number>();
  for (const b of work) {
    const c = b.category as keyof typeof PHRASE;
    counts.set(c, (counts.get(c) ?? 0) + 1);
  }
  return capital(
    ORDER.filter((c) => counts.has(c))
      .map((c) => phrase(c, counts.get(c)!))
      .join(', '),
  );
}

export type GroupStatus = 'running' | 'error' | 'ok';

/** Идёт хоть один — крутится; упал или отклонён хоть один — ✗; иначе ✓. */
export function groupStatus(tools: ToolItem[]): GroupStatus {
  if (tools.some((t) => t.status === 'running')) return 'running';
  if (tools.some((t) => t.status === 'error' || t.status === 'denied')) return 'error';
  return 'ok';
}

/** Карточка субагента: вызов (null — начало его ленты не загружено), лента внутри и все её элементы подряд. */
export type SubagentUnit = { kind: 'subagent'; id: string; call: ToolItem | null; units: ChatUnit[]; items: ChatItem[] };

export type ChatUnit = { kind: 'item'; item: ChatItem } | { kind: 'tools'; id: string; items: ChatItem[]; tools: ToolItem[] } | SubagentUnit;

/** Пояснение команды (`description` во вводе Bash) для показа; пусто, если та же строка уже показана выше (`shown`). */
export function inputNote(description: unknown, shown?: string | null): string {
  const note = typeof description === 'string' ? description.trim() : '';
  return note && note !== (shown ?? '').trim() ? note : '';
}

/** Группа из одного вызова (без размышлений) — сам вызов: раскрывается сразу вводом и результатом, без повтора строки. */
export function soleTool(unit: Extract<ChatUnit, { kind: 'tools' }>): ToolItem | null {
  return unit.items.length === 1 && unit.tools.length === 1 ? unit.tools[0] : null;
}

/** Входит в группу инструментов: вызов и размышления между вызовами. */
function groupable(item: ChatItem): boolean {
  // Картинка или файл, показанные владельцу, — всегда на виду, не в свёрнутой группе.
  if (item.kind === 'tool' && sharedMedia(item)) return false;
  return item.kind === 'tool' || item.kind === 'thinking';
}

/**
 * Лента для показа: подряд идущие вызовы инструментов между ответами модели — одной группой.
 * Разрешения, вопросы, ошибки, ответы и сообщения разрывают группу и всегда видны.
 * Вызов субагента (Task/Agent) — карточкой, его сообщения и инструменты (`parentId`) — только внутри неё,
 * сгруппированные так же; вложенный субагент — карточка в карточке.
 * `verbose` — прежний вид: каждый элемент сам по себе.
 */
export function groupChat(items: ChatItem[], verbose: boolean): ChatUnit[] {
  const byId = new Map(items.map((i) => [i.id, i]));
  const children = new Map<string, ChatItem[]>();
  // Верхний уровень; строка — id вызова, чьей ленты начало не загружено (карточка без вызова).
  const top: (ChatItem | string)[] = [];
  for (const item of items) {
    const p = parentOf(item);
    const parent = p === null ? undefined : byId.get(p);
    // Родитель есть, но это не вызов субагента (так не бывает, но не терять же элемент) — верхний уровень.
    if (p === null || p === item.id || (parent && !isSubagentCall(parent))) {
      top.push(item);
      continue;
    }
    let list = children.get(p);
    if (!list) {
      children.set(p, (list = []));
      if (!parent) top.push(p);
    }
    list.push(item);
  }
  // Вызовы, уже ставшие карточками (защита от петли в parentId).
  const seen = new Set<string>();
  const descendants = (id: string, visit: Set<string>): ChatItem[] =>
    (children.get(id) ?? []).flatMap((k) => (isSubagentCall(k) && !visit.has(k.id) ? (visit.add(k.id), [k, ...descendants(k.id, visit)]) : [k]));
  const card = (call: ToolItem | null, id: string): SubagentUnit => {
    seen.add(id);
    return { kind: 'subagent', id: `sa:${id}`, call, units: build(children.get(id) ?? []), items: descendants(id, new Set([id])) };
  };
  function build(list: (ChatItem | string)[]): ChatUnit[] {
    const out: ChatUnit[] = [];
    let run: ChatItem[] = [];
    const flush = () => {
      const tools = run.filter((i): i is ToolItem => i.kind === 'tool');
      if (tools.length) out.push({ kind: 'tools', id: `g:${run[0].id}`, items: run, tools });
      else for (const item of run) out.push({ kind: 'item', item });
      run = [];
    };
    for (const entry of list) {
      if (typeof entry === 'string') {
        flush();
        out.push(card(null, entry));
      } else if (isSubagentCall(entry) && !seen.has(entry.id)) {
        flush();
        out.push(card(entry, entry.id));
      } else if (!verbose && groupable(entry)) run.push(entry);
      else {
        flush();
        out.push({ kind: 'item', item: entry });
      }
    }
    flush();
    return out;
  }
  return build(top);
}
