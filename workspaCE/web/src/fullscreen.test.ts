import assert from 'node:assert/strict';
import { FS_PAIR_MS, FullscreenAnchor, canFullscreen, readFsAuto, topFromBottom, wantsAutoFullscreen, writeFsAuto } from './fullscreen.ts';

// До низа 500 px — scrollTop так, чтобы осталось 500; у самого низа — в конец; запаса мало — не ниже 0.
assert.equal(topFromBottom(500, 5000, 700), 3800);
assert.equal(topFromBottom(1, 5000, 700), 4300);
assert.equal(topFromBottom(9000, 5000, 700), 0);

// Лента 5000 px, окно 700 (окно чата 760), до низа 800: вход в полный экран (кнопка, потом рост окна на 104)
// — до низа снова 800, видимое у поля ввода стоит.
{
  const a = new FullscreenAnchor();
  a.scroll({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 700, h: 760 });
  assert.equal(a.mode(null, 1000), null);
  // Браузер при смене высоты прокрутил сам (scrollTop прежний) — снимок это не портит.
  a.scroll({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 804, h: 864 });
  assert.equal(a.resize({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 804, h: 864 }, 1100), 3396);
  // Выход по событию (Esc, «назад»), высота сменилась после него — снова 800 до низа.
  a.scroll({ scrollTop: 3396, scrollHeight: 5000, clientHeight: 804, h: 864 });
  assert.equal(a.mode({ scrollTop: 3396, scrollHeight: 5000, clientHeight: 804, h: 864 }, 5000), null);
  assert.equal(a.resize({ scrollTop: 3396, scrollHeight: 5000, clientHeight: 700, h: 760 }, 5050), 3500);
}

// Высота сменилась раньше события о выходе: поправка приходит с событием, по снимку до смены.
{
  const a = new FullscreenAnchor();
  a.scroll({ scrollTop: 3396, scrollHeight: 5000, clientHeight: 804, h: 864 });
  assert.equal(a.resize({ scrollTop: 3396, scrollHeight: 5000, clientHeight: 700, h: 760 }, 9000), null);
  assert.equal(a.mode({ scrollTop: 3396, scrollHeight: 5000, clientHeight: 700, h: 760 }, 9100), 3500);
  // Повторное событие ту же смену второй раз не правит.
  assert.equal(a.mode({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 700, h: 760 }, 9200), null);
}

// У самого низа: после смены высоты — снова в конце.
{
  const a = new FullscreenAnchor();
  a.scroll({ scrollTop: 4300, scrollHeight: 5000, clientHeight: 700, h: 760 });
  a.mode(null, 0);
  assert.equal(a.resize({ scrollTop: 4196, scrollHeight: 5000, clientHeight: 804, h: 864 }, 50), 4196);
}

// Смена высоты без смены режима (клавиатура, поворот) — ленту не трогаем, ни сразу, ни позже.
{
  const a = new FullscreenAnchor();
  a.scroll({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 700, h: 760 });
  assert.equal(a.resize({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 400, h: 460 }, 10_000), null);
  assert.equal(a.mode({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 400, h: 460 }, 10_000 + FS_PAIR_MS + 1), null);
  // Режим сменился давно — следующая смена высоты тоже не его.
  assert.equal(a.resize({ scrollTop: 3500, scrollHeight: 5000, clientHeight: 700, h: 760 }, 10_000 + 3 * FS_PAIR_MS), null);
}

// Высота та же (изменилась только лента: композер, сообщения) — не трогаем, снимок обновляется.
{
  const a = new FullscreenAnchor();
  a.scroll({ scrollTop: 100, scrollHeight: 5000, clientHeight: 700, h: 760 });
  a.mode(null, 0);
  assert.equal(a.resize({ scrollTop: 100, scrollHeight: 5000, clientHeight: 650, h: 760 }, 10), null);
}

// Кнопка: только где есть полный экран документа и панель не открыта уже на весь экран (PWA fullscreen).
const doc = (enabled: boolean, el: object | null, req = true) =>
  ({ fullscreenEnabled: enabled, fullscreenElement: el, documentElement: req ? { requestFullscreen() {} } : {} }) as unknown as Document;
const win = (fsMode: boolean) => ({ matchMedia: (q: string) => ({ matches: fsMode && q.includes('fullscreen') }) }) as unknown as Window;
assert.equal(canFullscreen(doc(true, null), win(false)), true);
// iOS Safari на iPhone: полного экрана документа нет.
assert.equal(canFullscreen(doc(false, null, false), win(false)), false);
assert.equal(canFullscreen(doc(true, null, false), win(false)), false);
// Установленная панель с display: fullscreen — уже на весь экран.
assert.equal(canFullscreen(doc(true, null), win(true)), false);
// Полный экран из кнопки (display-mode тоже fullscreen) — кнопка нужна для выхода.
assert.equal(canFullscreen(doc(true, {}), win(true)), true);

// Автовход по касанию: включён по умолчанию, не в полном экране, документ умеет.
assert.equal(wantsAutoFullscreen(true, doc(true, null), win(false)), true);
assert.equal(wantsAutoFullscreen(false, doc(true, null), win(false)), false);
assert.equal(wantsAutoFullscreen(true, doc(true, {}), win(false)), false);
assert.equal(wantsAutoFullscreen(true, doc(true, null), win(true)), false);
assert.equal(wantsAutoFullscreen(true, doc(false, null, false), win(false)), false);

// Выбор запоминается: по умолчанию включён, выход кнопкой выключает.
{
  const m = new Map<string, string>();
  const st = { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
  assert.equal(readFsAuto(st), true);
  writeFsAuto(st, false);
  assert.equal(readFsAuto(st), false);
  assert.equal(readFsAuto(null), true);
}

console.log('fullscreen ok');
