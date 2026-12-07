/**
 * Телефон: полный экран из вкладки браузера (кнопка в шапке чата). Chrome Android в полном экране прячет
 * адресную строку и системную панель навигации; свайп от края их показывает. iOS Safari полноэкранного
 * режима для документа не даёт — там кнопки нет (canFullscreen). Установленная панель (PWA, манифест
 * display: fullscreen) и так на весь экран — кнопка там тоже не нужна.
 *
 * Вход и выход меняют высоту окна, а с ней и ленты. Лента держится от низа (FullscreenAnchor): сколько
 * оставалось до низа до смены — столько и после, видимое у поля ввода стоит, у самого низа — остаётся внизу.
 */

/** Полный экран документа доступен и ещё не включён самой установленной панелью. */
export function canFullscreen(doc: Document = document, win: Window = window): boolean {
  if (!doc.fullscreenEnabled || typeof doc.documentElement.requestFullscreen !== 'function') return false;
  // display-mode: fullscreen совпадает и в полном экране из кнопки — тогда кнопка нужна, чтобы выйти.
  return !!doc.fullscreenElement || !win.matchMedia?.('(display-mode: fullscreen)').matches;
}

export function isFullscreen(doc: Document = document): boolean {
  return !!doc.fullscreenElement;
}

/** Запоминание выбора «полный экран по умолчанию»: кнопка выхода выключает автовход, кнопка входа — включает. */
export const FS_AUTO_KEY = 'desk.fsAuto';

export function readFsAuto(storage: Pick<Storage, 'getItem'> | null): boolean {
  try {
    return storage?.getItem(FS_AUTO_KEY) !== '0';
  } catch {
    return true;
  }
}

export function writeFsAuto(storage: Pick<Storage, 'setItem'> | null, on: boolean): void {
  try {
    storage?.setItem(FS_AUTO_KEY, on ? '1' : '0');
  } catch {
    /* хранилище недоступно — выбор не запоминается */
  }
}

/**
 * Автовход в полный экран по касанию: пока ярлык ещё не обновился до display: fullscreen (Chrome обновляет
 * его раз в сутки) или панель открыта во вкладке, документ входит в полный экран сам. Системная «назад»
 * закрывает полный экран документа раньше истории — следующее касание возвращает его. Выход кнопкой
 * автовход выключает (readFsAuto).
 */
export function wantsAutoFullscreen(auto: boolean, doc: Document = document, win: Window = window): boolean {
  return auto && !doc.fullscreenElement && canFullscreen(doc, win);
}

/** Войти в полный экран или выйти из него. Отказ браузера (нет жеста, запрет) — тихо, режим прежний. */
export function toggleFullscreen(doc: Document = document): Promise<void> {
  const p = doc.fullscreenElement ? doc.exitFullscreen() : doc.documentElement.requestFullscreen({ navigationUI: 'hide' });
  return p.catch(() => undefined);
}

/** Геометрия ленты: scrollTop, scrollHeight, clientHeight; h — высота окна чата (меняется со сменой режима). */
export type FeedGeom = { scrollTop: number; scrollHeight: number; clientHeight: number; h: number };

/** До низа ленты не больше стольких px — лента «внизу» и после смены высоты остаётся внизу. */
const AT_END_PX = 2;
/** Смена режима и смена высоты окна приходят в любом порядке и не в одном кадре: вторая из них считается
 *  частью той же смены, если пришла не позже стольких мс после первой. */
export const FS_PAIR_MS = 1000;

/** scrollTop, при котором до низа ленты остаётся dist (у самого низа — в конец). */
export function topFromBottom(dist: number, scrollHeight: number, clientHeight: number): number {
  const room = Math.max(0, scrollHeight - clientHeight);
  return dist <= AT_END_PX ? room : Math.max(0, room - dist);
}

/**
 * Якорь ленты на смену полного экрана. Снимок «сколько до низа» обновляется прокруткой, пока высота окна
 * чата прежняя; прокрутка, которую браузер сделал сам при смене высоты (поджал scrollTop), снимок не
 * портит — у неё уже другая высота. Смена высоты рядом со сменой режима (до или после неё, FS_PAIR_MS)
 * возвращает ленте прежнее расстояние до низа; прочие смены высоты (клавиатура, поворот) — не трогаем.
 */
export class FullscreenAnchor {
  /** До низа и высота окна при последней прокрутке на прежней высоте. */
  private dist = 0;
  private h = -1;
  /** Снимок до последней смены высоты и когда она была (если смена режима придёт после неё). */
  private prevDist = 0;
  private resizedAt = -Infinity;
  private fixed = true;
  private modeAt = -Infinity;

  /** Прокрутка ленты (человек, браузер или код). */
  scroll(g: FeedGeom): void {
    if (this.h >= 0 && Math.abs(g.h - this.h) > 0.5) return;
    this.h = g.h;
    this.dist = g.scrollHeight - g.scrollTop - g.clientHeight;
  }

  /** Высота окна чата могла измениться. Возвращает scrollTop для ленты или null — не трогать. */
  resize(g: FeedGeom, now: number): number | null {
    if (this.h < 0 || Math.abs(g.h - this.h) <= 0.5) {
      this.scroll(g);
      return null;
    }
    this.prevDist = this.dist;
    this.resizedAt = now;
    this.h = g.h;
    const paired = now - this.modeAt <= FS_PAIR_MS;
    this.fixed = paired;
    const top = paired ? topFromBottom(this.prevDist, g.scrollHeight, g.clientHeight) : null;
    this.dist = top === null ? g.scrollHeight - g.scrollTop - g.clientHeight : this.prevDist;
    return top;
  }

  /** Полный экран включился или выключился (событие или нажатие кнопки). Если высота уже сменилась до
   *  события и ленту не поправили — scrollTop для неё, иначе null (поправит resize). */
  mode(g: FeedGeom | null, now: number): number | null {
    this.modeAt = now;
    if (!g || this.fixed || now - this.resizedAt > FS_PAIR_MS) return null;
    this.fixed = true;
    this.dist = this.prevDist;
    return topFromBottom(this.prevDist, g.scrollHeight, g.clientHeight);
  }
}
