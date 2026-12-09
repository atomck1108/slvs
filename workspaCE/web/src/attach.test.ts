// Тесты вставки и уменьшения картинок: `yarn test`.
import assert from 'node:assert/strict';
import { classifyDrop, classifyPaste, fetchSystemClipboard, formatSize, isFileDrag, parseUriList, shrinkPlan, uploadBatches, BATCH_CHARS, MAX_ATTACHMENT, tooBig, type ClipboardLike } from './attach.ts';

// text/uri-list (Dolphin), gnome-copied-files (Nautilus), %XX, localhost, комментарии.
assert.deepEqual(parseUriList('file:///home/u/%D0%A1%D0%BA%D1%80%D0%B8%D0%BD%201.png\r\nfile:///tmp/a.txt\r\n'), ['/home/u/Скрин 1.png', '/tmp/a.txt']);
assert.deepEqual(parseUriList('copy\nfile:///home/u/x.log'), ['/home/u/x.log']);
assert.deepEqual(parseUriList('# c\nfile://localhost/etc/hosts'), ['/etc/hosts']);
assert.deepEqual(parseUriList('/home/u/a.png\n/home/u/b.png'), ['/home/u/a.png', '/home/u/b.png']);
assert.deepEqual(parseUriList('привет\n/home/u/a.png'), [], 'текст с путём — не список файлов');
assert.deepEqual(parseUriList('file://host/x'), []);
assert.deepEqual(parseUriList('file:///bad%zz'), []);

// Уменьшение: большие и огромные по пикселям — да; маленький скрин интерфейса — нет; GIF — нет.
assert.equal(shrinkPlan(400_000, 1920, 1080, 'image/png'), null);
assert.deepEqual(shrinkPlan(7_400_000, 3840, 2160, 'image/png'), { width: 2560, height: 1440 });
assert.deepEqual(shrinkPlan(3_200_000, 1920, 1080, 'image/png'), { width: 1920, height: 1080 });
assert.deepEqual(shrinkPlan(900_000, 6000, 1000, 'image/jpeg'), { width: 2560, height: 427 });
assert.equal(shrinkPlan(9_000_000, 4000, 4000, 'image/gif'), null);
assert.equal(formatSize(7_759_462), '7,4 МБ');

// Вставка: items (картинка из Spectacle/браузера), files, списки путей, текст, пусто.
const file = { name: 'image.png', type: 'image/png', size: 10 } as File;
const fake = (o: Partial<ClipboardLike> & { data?: Record<string, string> }): ClipboardLike => ({
  items: o.items,
  files: o.files,
  types: o.types ?? Object.keys(o.data ?? {}),
  getData: (t) => o.data?.[t] ?? '',
});
assert.deepEqual(classifyPaste(fake({ items: [{ kind: 'file', type: 'image/png', getAsFile: () => file }], types: ['Files'] })), { kind: 'files', files: [file] });
assert.deepEqual(classifyPaste(fake({ files: [file], types: ['Files'] })), { kind: 'files', files: [file] });
assert.deepEqual(
  classifyPaste(fake({ data: { 'text/uri-list': 'file:///home/u/shot.png', 'text/plain': '/home/u/shot.png' } })),
  { kind: 'paths', paths: ['/home/u/shot.png'] },
);
assert.deepEqual(classifyPaste(fake({ data: { 'x-special/gnome-copied-files': 'copy\nfile:///a/b.pdf' } })), { kind: 'paths', paths: ['/a/b.pdf'] });
assert.deepEqual(classifyPaste(fake({ data: { 'text/plain': 'file:///a/b.pdf' } })), { kind: 'paths', paths: ['/a/b.pdf'] });
assert.deepEqual(classifyPaste(fake({ data: { 'text/plain': '/home/u/notes.txt' } })), { kind: 'text' });
assert.deepEqual(classifyPaste(fake({ data: { 'text/plain': 'обычный текст' } })), { kind: 'text' });
assert.deepEqual(classifyPaste(fake({ types: [] })), { kind: 'empty' });
// WebKitGTK: Dolphin «Копировать» — тип text/uri-list объявлен, а getData пустой (проверено в MiniBrowser
// с xclip): не текст, а системный буфер через сервер.
assert.deepEqual(classifyPaste({ types: ['text/uri-list'], getData: () => '' }), { kind: 'empty' });
assert.deepEqual(classifyPaste({ types: ['Files'], getData: () => '' }), { kind: 'empty' });
assert.deepEqual(classifyPaste({ types: ['image/png'], getData: () => '' }), { kind: 'empty' });
// Обычный текст рядом с пустым списком — текст.
assert.deepEqual(classifyPaste(fake({ data: { 'text/uri-list': '', 'text/plain': 'привет' } })), { kind: 'text' });

// Перетаскивание: файлы, ссылки file:// (Dolphin), но не http и не карточка доски.
assert.ok(isFileDrag(['Files']) && isFileDrag(['text/uri-list']) && !isFileDrag(['text/plain']) && !isFileDrag([]));
assert.deepEqual(classifyDrop({ files: [file], types: ['Files'], getData: () => '' }), { kind: 'files', files: [file] });
assert.deepEqual(classifyDrop({ files: [], types: ['text/uri-list'], getData: () => 'file:///home/u/%D1%81%D0%BA%D1%80%D0%B8%D0%BD.png\r\n' }), { kind: 'paths', paths: ['/home/u/скрин.png'] });
assert.deepEqual(classifyDrop({ files: [], types: ['text/uri-list'], getData: () => 'https://example.com/a.png' }), { kind: 'none' });
// WebKitGTK 2.54: файл из другого окна — пустой text/uri-list, путь только в text/html.
const wk = (html: string, types = ['text/uri-list', 'text/html']) => classifyDrop({ files: [], types, getData: (t) => (t === 'text/html' ? html : '') });
assert.deepEqual(wk('<a >file:///tmp/a%20b/note.txt</a>'), { kind: 'paths', paths: ['/tmp/a b/note.txt'] });
assert.deepEqual(wk('<a href="file:///x/1.png">file:///x/1.png</a><a>file:///x/R&amp;D.png</a>'), { kind: 'paths', paths: ['/x/1.png', '/x/R&D.png'] });
assert.deepEqual(wk('<a>file:///x/1.png</a>', ['text/html']), { kind: 'none' }, 'простой бросок разметки (не ссылок) файлом не считается');
assert.deepEqual(wk('<a href="https://example.com">site</a>'), { kind: 'none' });

// Системный буфер: команда окна, затем сервер; ошибки обоих — в тексте.
{
  const png = { name: 'буфер.png', mime: 'image/png', data: 'iVBO' };
  const serverOk = (async () => new Response(JSON.stringify({ files: [png] }), { status: 200 })) as typeof fetch;
  const serverDown = (async () => new Response(JSON.stringify({ error: 'Буфер обмена недоступен: нет wl-paste (пакет wl-clipboard)' }), { status: 500 })) as typeof fetch;
  const noFetch = (async () => {
    throw new Error('сервер не нужен');
  }) as typeof fetch;
  let called = '';
  const win = async (cmd: string) => {
    called = cmd;
    return { files: [png], text: undefined };
  };
  assert.deepEqual(await fetchSystemClipboard(win, noFetch), { files: [png], text: '' });
  assert.equal(called, 'read_clipboard');
  assert.deepEqual(await fetchSystemClipboard(async () => ({ files: [], text: 'привет' }), noFetch), { files: [], text: 'привет' });
  const winDown = async () => {
    throw 'Буфер обмена недоступен: Unknown error (нет WAYLAND_DISPLAY и DISPLAY)';
  };
  assert.deepEqual(await fetchSystemClipboard(winDown, serverOk), { files: [png], text: '' });
  assert.deepEqual(await fetchSystemClipboard(null, serverOk), { files: [png], text: '' });
  await assert.rejects(fetchSystemClipboard(winDown, serverDown), /WAYLAND_DISPLAY.*сервер: Буфер обмена недоступен: нет wl-paste/);
  await assert.rejects(fetchSystemClipboard(null, serverDown), (e: Error) => e.message === 'Буфер обмена недоступен: нет wl-paste (пакет wl-clipboard)');
}

console.log('все тесты вложений прошли');

// Больше 10 файлов: пачки по 10 (и по размеру), порядок сохраняется.
{
  const files = Array.from({ length: 23 }, (_, i) => ({ name: `f${i}`, data: 'x'.repeat(10) }));
  const batches = uploadBatches(files);
  assert.deepEqual(batches.map((b) => b.length), [10, 10, 3]);
  assert.deepEqual(batches.flat().map((f) => f.name), files.map((f) => f.name));
  assert.deepEqual(uploadBatches(files.slice(0, 4), 10, 25).map((b) => b.length), [2, 2]);
  assert.deepEqual(uploadBatches([{ data: 'x'.repeat(100) }], 10, 25).map((b) => b.length), [1]);
}

// Файлы по 50 МБ: каждый в base64 (~67 МБ) — своей пачкой, тело запроса меньше серверного MAX_BODY (~101 МБ).
{
  const big = { data: { length: Math.ceil(MAX_ATTACHMENT / 3) * 4 } as unknown as string };
  assert.ok(big.data.length <= BATCH_CHARS && BATCH_CHARS < 101 * 1024 * 1024);
  assert.deepEqual(uploadBatches([big, big, big]).map((b) => b.length), [1, 1, 1]);
  assert.equal(tooBig('a.bin'), 'Файл больше 50 МБ: a.bin');
}
