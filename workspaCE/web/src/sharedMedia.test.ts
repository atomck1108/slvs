import assert from 'node:assert/strict';
import type { ChatItem } from '../../shared/types.ts';
import { localImageUrl, readImagePath, sharedMedia } from './sharedMedia.ts';
import { groupChat, toolBrief } from './toolBrief.ts';

const tool = (name: string, input: unknown, result: string | null, status: 'ok' | 'error' | 'running' = 'ok'): ChatItem => ({
  kind: 'tool',
  id: `t${Math.random()}`,
  ts: '2026-11-14T10:00:00Z',
  name,
  input,
  status,
  result,
  parentId: null,
});

const shown = JSON.stringify({
  ok: true,
  shown: 'image',
  name: 'menu.png',
  url: '/api/claude/uploads/mega/shared/1-a-menu.png',
  preview: '/api/claude/uploads/mega/shared/1-a-menu.preview.png',
  caption: 'Главное меню',
  size: 2048,
  mime: 'image/png',
});

const m = sharedMedia(tool('mcp__slvs__show_image', { path: '/x/menu.png' }, shown));
assert.ok(m);
assert.equal(m.shown, 'image');
assert.equal(m.caption, 'Главное меню');
assert.equal(m.preview, '/api/claude/uploads/mega/shared/1-a-menu.preview.png');
// Идёт, ошибка, чужой инструмент, чужой адрес — не показ.
assert.equal(sharedMedia(tool('mcp__slvs__show_image', {}, shown, 'running')), null);
assert.equal(sharedMedia(tool('mcp__slvs__show_image', {}, 'Файл вне папок', 'error')), null);
assert.equal(sharedMedia(tool('mcp__web__fetch_url', {}, shown)), null);
assert.equal(sharedMedia(tool('mcp__slvs__show_image', {}, JSON.stringify({ shown: 'image', url: 'https://evil/x.png' }))), null);
assert.equal(sharedMedia(tool('mcp__slvs__show_image', {}, JSON.stringify({ shown: 'image', url: 'javascript:alert(1)' }))), null);
assert.equal(sharedMedia(tool('mcp__slvs__show_image', {}, 'не json')), null);
const file = sharedMedia(tool('mcp__slvs__share_file', {}, JSON.stringify({ shown: 'file', name: 'game.log', url: '/api/claude/uploads/mega/shared/2-b-game.log' })));
assert.equal(file?.shown, 'file');
assert.equal(file?.preview, null);

// Read картинки — миниатюра; текст и ошибка — нет.
assert.equal(readImagePath(tool('Read', { file_path: '/tmp/shot.PNG' }, '[image]')), '/tmp/shot.PNG');
assert.equal(readImagePath(tool('Read', { file_path: '/x/a.ts' }, '')), null);
assert.equal(readImagePath(tool('Read', { file_path: '/tmp/shot.png' }, 'no such file', 'error')), null);
assert.equal(localImageUrl('/tmp/а б.png'), '/api/claude/local-image?path=%2Ftmp%2F%D0%B0%20%D0%B1.png');

// Показанное не прячется в группу инструментов: стоит отдельно, между вызовами.
const items: ChatItem[] = [tool('Bash', { command: 'ls' }, ''), tool('mcp__slvs__show_image', {}, shown), tool('Read', { file_path: '/a.png' }, '')];
const units = groupChat(items, false);
assert.deepEqual(
  units.map((u) => u.kind),
  ['tools', 'item', 'tools'],
);
// Пока вызов идёт — обычный вызов в группе.
assert.equal(groupChat([tool('Bash', {}, ''), tool('mcp__slvs__show_image', {}, null, 'running')], false).length, 1);
assert.equal(toolBrief('mcp__slvs__show_image', { path: '/x/menu.png' }).text, 'Показана картинка menu.png');
assert.equal(toolBrief('mcp__slvs__share_file', { path: '/x/game.log' }).text, 'Отдан файл game.log');

console.log('sharedMedia: ok');
