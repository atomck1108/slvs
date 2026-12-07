import assert from 'node:assert/strict';
import type { ChatItem } from '../../shared/types.ts';
import { basename, groupChat, groupHeadline, groupStatus, inputNote, plural, soleTool, toolBrief, type ChatUnit, type ToolItem } from './toolBrief.ts';
import { subagentDurationMs, subagentState, subagentSummary, subagentTitle, windowWithSubagents } from './subagents.ts';

const b = (name: string, input: unknown, result: string | null = null) => toolBrief(name, input, result).text;

// Bash: описание от Claude Code, иначе суть команды без пролога.
assert.equal(b('Bash', { command: 'git status', description: 'Show working tree status' }), 'Show working tree status');
assert.equal(b('Bash', { command: 'git status' }), 'Команда: git status');
assert.equal(b('Bash', { command: 'R=/home/user/x; echo "$R" | head' }), 'Команда: echo "$R"');
assert.equal(b('Bash', { command: 'cd /home/user/proj && FOO=1 yarn test --silent' }), 'Команда: yarn test --silent');
assert.equal(b('Bash', { command: '# комментарий\nls -la' }), 'Команда: ls -la');
const long = b('Bash', { command: `python3 -c "${'x'.repeat(300)}"` });
assert.ok(long.length <= 'Команда: '.length + 48 && long.endsWith('…'), long);
assert.ok(b('Bash', { command: 'a', description: 'д'.repeat(200) }).length <= 80);

// Файлы, в том числе кириллица и пути Windows.
assert.equal(b('Read', { file_path: 'C:\\Users\\user\\проект\\main.rs' }), 'Прочитан файл main.rs');
assert.equal(b('Edit', { file_path: '/x/web/src/App.tsx', old_string: 'a', new_string: 'b' }), 'Изменён App.tsx');
assert.equal(b('Write', { file_path: '/x/новый.ts', content: '' }), 'Создан новый.ts');
assert.equal(b('NotebookEdit', { notebook_path: '/x/a.ipynb' }), 'Изменён a.ipynb');
assert.equal(basename('/a/b/'), 'b');

// Поиск.
assert.equal(b('Grep', { pattern: 'ChatItem::Tool', path: '/x/desk-rs/crates' }), 'Поиск «ChatItem::Tool» в crates');
assert.equal(b('Grep', { pattern: 'задача' }), 'Поиск «задача»');
assert.equal(b('Glob', { pattern: '**/*.tsx' }), 'Поиск файлов «**/*.tsx»');
assert.ok(b('Grep', { pattern: 'ф'.repeat(100) }).endsWith('…»'));

// Сеть.
assert.equal(b('WebFetch', { url: 'https://docs.anthropic.com/en/docs/x?y=1' }), 'Открыт docs.anthropic.com');
assert.equal(b('WebFetch', { url: 'not a url' }), 'Открыт not a url');
assert.equal(b('WebSearch', { query: 'godot 4.6 jolt' }), 'Поиск в сети «godot 4.6 jolt»');

// Субагенты и навыки.
assert.equal(b('Task', { description: 'Найти обработчик', prompt: '…' }), 'Субагент: Найти обработчик');
assert.equal(b('Skill', { skill: 'verify' }), 'Навык: verify');

// План: прогресс, а не работа.
const todos = { todos: [{ status: 'completed' }, { status: 'completed' }, { status: 'completed' }, { status: 'in_progress' }, {}, {}, {}] };
assert.deepEqual(toolBrief('TodoWrite', todos), { text: 'Обновлён план (3/7)', category: 'plan' });
assert.equal(b('TaskCreate', { subject: 'Написать тесты' }), 'В план: Написать тесты');
assert.equal(b('TaskUpdate', { taskId: '3', status: 'completed' }), 'Пункт плана #3 — выполнен');

// MCP: наши доски — по-человечески, прочие — «сервер: инструмент».
assert.equal(b('mcp__slvs__create_task', { title: 'Починить чат' }, '{"id":"ab12cd34","status":"backlog"}'), 'Создана задача «Починить чат»');
assert.equal(b('mcp__slvs__create_task', { title: 'Починить чат' }, '{"id":"ab12cd34","number":12}'), 'Создана задача #12 «Починить чат»');
assert.equal(b('mcp__slvs__move_task', { task_id: '7', action: 'review' }), 'Задача #7 → на проверку');
assert.equal(b('mcp__slvs__move_task', { task_id: 'ab12cd34', action: 'move_to_running' }), 'Задача ab12cd34 → в работу');
assert.equal(b('mcp__slvs__list_tasks', {}), 'Просмотрена доска');
assert.equal(b('mcp__agtx__send_to_task', { task_id: '5', message: 'x' }), 'Сообщение задаче #5');
assert.equal(b('mcp__slvs__new_thing', {}), 'Доска: new thing');
assert.equal(b('mcp__grafana__query_prometheus', { expr: 'up' }), 'grafana: query prometheus');
assert.equal(b('mcp__redmine__request', { method: 'get', path: '/issues/1.json' }), 'Redmine: GET /issues/1.json');
assert.equal(b('Unknown', { foo: 'bar' }), 'Unknown: bar');

// Числа.
assert.deepEqual([1, 2, 5, 11, 21, 22, 112].map((n) => plural(n, 'а', 'ы', '')), ['а', 'ы', '', '', 'а', 'ы', '']);

// Группы.
let n = 0;
const tool = (name: string, input: unknown, status: ToolItem['status'] = 'ok', parentId: string | null = null): ToolItem => ({
  kind: 'tool',
  id: `t${++n}`,
  ts: '',
  name,
  input,
  status,
  result: null,
  parentId,
});
const text = (t: string, parentId: string | null = null): ChatItem => ({ kind: 'assistant', id: `a${++n}`, ts: '', text: t, streaming: false, parentId });
const bash = (c: string, s: ToolItem['status'] = 'ok') => tool('Bash', { command: c }, s);
const read = (f: string) => tool('Read', { file_path: f });

assert.equal(groupHeadline([bash('a'), bash('b'), bash('c'), bash('d'), read('/x/a'), read('/x/b')]), 'Выполнено 4 команды, прочитано 2 файла');
assert.equal(groupHeadline([bash('a'), read('/x/a')]), 'Выполнена 1 команда, прочитан 1 файл');
assert.equal(groupHeadline([read('/x/один.md')]), 'Прочитан файл один.md');
assert.equal(
  groupHeadline([tool('Edit', { file_path: '/a' }), tool('Edit', { file_path: '/b' }), tool('Write', { file_path: '/c' }), tool('Grep', { pattern: 'x' })]),
  'Изменено 2 файла, создан 1 файл, выполнен 1 поиск',
);
assert.equal(groupHeadline([tool('mcp__slvs__list_tasks', {}), tool('mcp__slvs__create_task', { title: 'x' }), tool('mcp__x__y', {})]), '2 действия на доске, 1 вызов MCP');
// План в счёт не идёт; одни обновления плана — подпись последнего.
assert.equal(groupHeadline([tool('TodoWrite', todos), bash('ls'), bash('pwd')]), 'Выполнено 2 команды');
assert.equal(groupHeadline([tool('TodoWrite', { todos: [{}] }), tool('TodoWrite', todos)]), 'Обновлён план (3/7)');
// Вызовы субагента не считаются отдельно.
assert.equal(groupHeadline([tool('Task', { description: 'Поиск' }), tool('Read', { file_path: '/a' }, 'ok', 't1'), bash('x')]), 'Выполнена 1 команда, запущен 1 субагент');

assert.equal(groupStatus([bash('a'), bash('b', 'running')]), 'running');
assert.equal(groupStatus([bash('a'), bash('b', 'error')]), 'error');
assert.equal(groupStatus([bash('a'), bash('b', 'denied')]), 'error');
assert.equal(groupStatus([bash('a')]), 'ok');

// Пояснение команды в запросе разрешения не повторяется, если совпадает с описанием запроса.
assert.equal(inputNote('Проверки от пользователя ci', 'Проверки от пользователя ci'), '');
assert.equal(inputNote(' Проверки ', 'Проверки'), '');
assert.equal(inputNote('Проверки', null), 'Проверки');
assert.equal(inputNote('Проверки', 'Запуск yarn'), 'Проверки');
assert.equal(inputNote(undefined, 'x'), '');

// Лента: вызовы между ответами — одна группа; разрешения, ответы, ошибки разрывают.
const user: ChatItem = { kind: 'user', id: 'u', ts: '', text: 'привет', withContext: false };
const thinking: ChatItem = { kind: 'thinking', id: 'th', ts: '', text: 'хм' };
const perm: ChatItem = {
  kind: 'permission', id: 'p', ts: '', toolName: 'Bash', toolUseId: null, input: {}, title: null, description: null, reason: null,
  canRemember: false, rememberLabel: null, defaultToNo: false, questions: null, status: 'pending',
};
const notice: ChatItem = { kind: 'notice', id: 'n', ts: '', level: 'error', text: 'упало' };
const t1 = bash('a');
const t2 = read('/x');
const t3 = bash('b');
const t4 = bash('c');
const answer = text('Готово');
const items: ChatItem[] = [user, t1, thinking, t2, perm, t3, notice, t4, answer];
const units = groupChat(items, false);
const shapeOf = (list: ChatUnit[]): unknown[] =>
  list.map((u) => (u.kind === 'tools' ? `G[${u.items.map((i) => i.id).join(',')}]` : u.kind === 'subagent' ? { card: u.call?.id ?? u.id, units: shapeOf(u.units) } : u.item.id));
assert.deepEqual(shapeOf(units), ['u', `G[${t1.id},th,${t2.id}]`, 'p', `G[${t3.id}]`, 'n', `G[${t4.id}]`, answer.id]);
const g = units[1];
assert.ok(g.kind === 'tools' && g.tools.length === 2 && g.id === `g:${t1.id}`);
// Размышления без вызовов — сами по себе.
assert.deepEqual(groupChat([user, thinking, answer], false).map((u) => u.kind), ['item', 'item', 'item']);
// Подробный вид — как раньше: каждый элемент отдельно.
assert.deepEqual(groupChat(items, true).map((u) => u.kind), items.map(() => 'item'));

// Субагенты (parentId): вызов Task/Agent — карточкой, его текст и инструменты — только внутри неё, сгруппированные
// как в основной ленте; два параллельных — две карточки, вложенный — карточка в карточке.
{
  const a = tool('Agent', { description: 'Тесты', subagent_type: 'general-purpose' }, 'running');
  const b = tool('Task', { description: 'Поиск' });
  const aText = text('работаю', a.id);
  const aBash = tool('Bash', { command: 'yarn test' }, 'running', a.id);
  const bRead = tool('Read', { file_path: '/x' }, 'ok', b.id);
  const nested = tool('Agent', { description: 'Глубже' }, 'ok', b.id);
  const nGrep = tool('Grep', { pattern: 'p' }, 'ok', nested.id);
  const nText = text('нашла', nested.id);
  const bText = text('итог поиска', b.id);
  const answer2 = text('Оба готовы');
  const feed: ChatItem[] = [user, a, b, aText, bRead, nested, nGrep, aBash, nText, bText, answer2];
  const u = groupChat(feed, false);
  assert.deepEqual(shapeOf(u), [
    'u',
    { card: a.id, units: [aText.id, `G[${aBash.id}]`] },
    { card: b.id, units: [`G[${bRead.id}]`, { card: nested.id, units: [`G[${nGrep.id}]`, nText.id] }, bText.id] },
    answer2.id,
  ]);
  const cardB = u[2];
  assert.ok(cardB.kind === 'subagent');
  assert.deepEqual(
    cardB.items.map((i) => i.id),
    [bRead.id, nested.id, nGrep.id, nText.id, bText.id],
    'элементы карточки — вся её лента, со вложенной',
  );
  // В ленте родителя нет элементов субагентов: ни отдельно, ни в группах.
  const topIds = u.flatMap((x) => (x.kind === 'item' ? [x.item.id] : x.kind === 'tools' ? x.items.map((i) => i.id) : []));
  for (const child of [aText, aBash, bRead, nested, nGrep, nText, bText]) assert.ok(!topIds.includes(child.id), child.id);
  // Группа из одного вызова (Read вложенного) — сам вызов: раскрытие без повтора его строки; из двух — список.
  const nestedCard = cardB.units[1];
  assert.ok(nestedCard.kind === 'subagent');
  const sole = nestedCard.units[0];
  assert.ok(sole.kind === 'tools');
  assert.equal(soleTool(sole), nGrep, 'в группе один вызов — показывается одной строкой');
  assert.ok(g.kind === 'tools' && soleTool(g) === null, 'несколько вызовов и размышление — обычная группа');
  const two = groupChat([t1, t3], false)[0];
  assert.ok(two.kind === 'tools' && soleTool(two) === null);
  // Подробный вид: карточки те же, внутри — по элементу.
  assert.deepEqual(shapeOf(groupChat(feed, true)).slice(1, 2), [{ card: a.id, units: [aText.id, aBash.id] }]);
  // Начало ленты субагента не загружено — карточка без вызова на месте первого элемента.
  const orphan = groupChat([user, bRead, bText, answer2], false);
  assert.deepEqual(shapeOf(orphan), ['u', { card: `sa:${b.id}`, units: [`G[${bRead.id}]`, bText.id] }, answer2.id]);
  // Родитель — не субагент (Bash): элемент не теряется, идёт в ленту.
  assert.deepEqual(shapeOf(groupChat([t1, text('x', t1.id)], false)).length, 2);

  // Окно хвоста: субагент, начатый до окна, — целиком.
  assert.deepEqual(windowWithSubagents(feed, 7).map((i) => i.id), feed.slice(1).map((i) => i.id), 'карточки a и b — целиком, user — за окном');
  assert.deepEqual(windowWithSubagents([user, t1, t2, answer], 2).map((i) => i.id), [t2.id, answer.id], 'без субагентов — обычный хвост');

  // Карточка: состояние, длительность, итог, заголовок.
  assert.equal(subagentState(a, []), 'running');
  assert.equal(subagentState({ ...a, subagent: { background: true } }, []), 'background');
  assert.equal(subagentState({ ...b, status: 'denied' }, []), 'error');
  assert.equal(subagentState(null, [aBash]), 'running');
  const timed = { ...b, ts: '2026-12-02T10:00:00.000Z', endTs: '2026-12-02T10:01:05.000Z' };
  assert.equal(subagentDurationMs(timed, 0), 65_000);
  assert.equal(subagentDurationMs({ ...timed, status: 'running', endTs: undefined }, Date.parse('2026-12-02T10:00:07.000Z')), 7000);
  assert.equal(subagentDurationMs({ ...timed, endTs: undefined }, 0), null);
  assert.equal(subagentSummary({ ...b, result: 'Нашла\n\nтри места' }, []), 'Нашла три места');
  assert.equal(subagentSummary(a, [aText, aBash]), 'Команда: yarn test');
  assert.deepEqual(subagentTitle(a), { description: 'Тесты', type: 'general-purpose', prompt: '' });
}

// MCP «web» панели.
assert.equal(b('mcp__web__web_search', { query: 'godot jolt' }, 'Поиск «godot jolt» — 8 результатов (Brave Search)\n\n1. …'), 'Поиск в сети «godot jolt» — 8 результатов');
assert.equal(b('mcp__web__web_search', { query: 'q' }), 'Поиск в сети «q»');
assert.equal(b('mcp__web__fetch_url', { url: 'https://example.com/a?b' }), 'Открыта страница example.com');
console.log('toolBrief: ok');
