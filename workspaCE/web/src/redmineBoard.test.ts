import assert from 'node:assert/strict';
import type { Stage, TaskSummary } from '../../shared/types.ts';
import { DEFAULT_COLUMN_SETTINGS, layoutColumns } from './boardColumns.ts';
import { matchesRedmine, redmineBoard, redmineColumn, redmineCounts, redmineRepos } from './redmineBoard.ts';

const task = (id: number, stage: Stage, repos: string[] = [], branches: string[] = [], title = `Задача ${id}`) =>
  ({
    id,
    title,
    stage,
    projects: repos.map((name) => ({ name, source: 'note', known: true })),
    branches: branches.map((repo) => ({ repo, branch: `feature/${id}` })),
    readiness: { percent: 10 },
  }) as unknown as TaskSummary;

// Этап Redmine → колонка: Новые — Backlog, В работе — Running, ревью и тест — Review, деплой — Done, закрытые — нет.
assert.deepEqual(
  (['new', 'dev', 'review', 'test', 'deploy', 'done'] as Stage[]).map(redmineColumn),
  ['backlog', 'running', 'review', 'review', 'done', null],
);

// Репозитории — из проектов и веток, без повторов; неизвестные проекты не считаются.
const odd = task(1, 'dev', ['server'], ['server', 'client']);
odd.projects.push({ name: 'старый', source: 'guess', known: false });
assert.deepEqual(redmineRepos(odd), ['server', 'client']);

// Поиск: номер целиком или слово заголовка.
assert.ok(matchesRedmine(task(12348, 'new', [], [], 'Кнопка входа'), '#12348'));
assert.ok(!matchesRedmine(task(12348, 'new'), '1234'));
assert.ok(matchesRedmine(task(12348, 'new', [], [], 'Кнопка входа'), 'кнопка'));

const all = [task(1, 'new', ['server']), task(2, 'dev', [], ['client']), task(3, 'review'), task(4, 'test', ['server']), task(5, 'deploy'), task(6, 'done'), task(7, 'dev', ['server'])];
// Задача 7 уже на доске — только своя карточка; закрытая 6 не показывается.
let b = redmineBoard(all, new Set([7]), null, '');
assert.equal(b.total, 5);
assert.deepEqual(Object.fromEntries(Object.entries(b.byStatus).map(([k, v]) => [k, v.map((t) => t.id)])), { backlog: [1], running: [2], review: [3, 4], done: [5] });
assert.deepEqual(b.byRepo, { server: 2, client: 1 });
// Фильтр репозитория: задача без репозитория пропадает; счётчики — по-прежнему без фильтра.
b = redmineBoard(all, new Set([7]), 'server', '');
assert.deepEqual(Object.values(b.byStatus).flat().map((t) => t.id), [1, 4]);
assert.equal(b.total, 5);
// Поиск сужает колонки.
assert.deepEqual(Object.values(redmineBoard(all, new Set(), null, '#3').byStatus).flat().map((t) => t.id), [3]);

// Скрытая пустая Review с карточками Redmine становится видна; скрытая вручную — считает их.
const counts = redmineCounts(redmineBoard(all, new Set([7]), null, ''));
let l = layoutColumns([], DEFAULT_COLUMN_SETTINGS, new Set(), counts);
assert.deepEqual(l.visible.map((v) => v.col.key), ['backlog', 'running', 'review', 'done']);
l = layoutColumns([], { ...DEFAULT_COLUMN_SETTINGS, hiddenColumns: ['review'] }, new Set(), counts);
assert.deepEqual(l.hidden.map((h) => [h.col.key, h.count]), [['planning', 0], ['review', 2]]);
// Этапы отметками: «В работе» собирает Running и Review.
l = layoutColumns([], { ...DEFAULT_COLUMN_SETTINGS, mergePhases: true }, new Set(), counts);
assert.deepEqual(l.visible.map((v) => v.col.key), ['backlog', 'active', 'done']);
console.log('redmineBoard: ok');
