// Нативное поле ввода чата в окне S.L.V.S. (desk-app на Linux, `desk-rs/crates/desk-app/src/native_composer.rs`).
//
// В WebKitGTK весь JS, раскладка и отрисовка страницы — один главный поток: длинный рендер, стрим или
// нагрузка на ПК задерживали нажатия в <textarea> на сотни миллисекунд. В окне S.L.V.S. текст набирается
// в виджете GTK поверх страницы, а <textarea> композера остаётся местом под него: рамка, подсказка и
// кнопки — страницы. Страница сообщает окну место, стиль и флаги; окно — пусто/не пусто, отправку по
// Enter, высоту по тексту, фокус, вставку файлов, брошенные файлы, Ctrl+W и Escape.
// В браузере и на телефоне команды окна `composer` нет — остаётся обычный <textarea>.
import { expandSelection, type Range } from './expandSelection.ts';
import { noteTyping } from './typing.ts';

export interface NativeRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface NativeStyle {
  fontFamily: string;
  fontSize: number;
  fontWeight: string;
  lineHeight: number;
  color: string;
  caret: string;
  selection: string;
  selectionColor: string;
  padding: [number, number, number, number];
  minHeight: number;
  maxHeight: number;
}

/** Что окно сообщает композеру. */
export interface NativeEvents {
  empty(empty: boolean): void;
  submit(text: string): void;
  /** Ctrl+V, а в буфере картинка или файлы: прочитать системный буфер (`read_clipboard`). */
  paste(): void;
  /** Брошенные на поле файлы: ссылки file:// через перевод строки. */
  drop(uris: string): void;
  /** Escape и стрелка вверх в пустом поле; true — композер обработал сам (правка сообщения). */
  key?(key: 'Escape' | 'ArrowUp'): boolean;
  /** Текст поля мог измениться (печатают, стало пусто/непусто): сохранить черновик. */
  change?(): void;
}

export interface Msg {
  id: string;
  t: string;
  v?: unknown;
  text?: string;
  uris?: string;
  start?: number;
  end?: number;
  shrink?: boolean;
  key?: string;
}

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

function invoker(): Invoke | null {
  if (typeof window === 'undefined') return null;
  const i = (window as unknown as { __TAURI_INTERNALS__?: { invoke?: Invoke } }).__TAURI_INTERNALS__?.invoke;
  return typeof i === 'function' ? (cmd, args) => i(cmd, args) : null;
}

const px = (v: string) => {
  const n = parseFloat(v);
  return Number.isFinite(n) ? n : 0;
};

/** Вид текста поля для GTK — из вычисленного стиля <textarea>. */
const TRANSPARENT = /^(transparent|rgba\(0, 0, 0, 0\))$/;

/**
 * Вид текста поля для GTK — из вычисленного стиля <textarea>. Под нативным полем текст и каретка
 * <textarea> прозрачны (`.native-under`): тогда цвет — `inherited` (цвет рамки композера).
 */
export function styleOf(cs: Pick<CSSStyleDeclaration, 'fontFamily' | 'fontSize' | 'fontWeight' | 'lineHeight' | 'color' | 'caretColor' | 'paddingTop' | 'paddingRight' | 'paddingBottom' | 'paddingLeft' | 'borderTopWidth' | 'borderRightWidth' | 'borderBottomWidth' | 'borderLeftWidth' | 'minHeight' | 'maxHeight'>, selection?: { backgroundColor: string; color: string }, inherited = ''): NativeStyle {
  const fontSize = px(cs.fontSize) || 14;
  const lineHeight = cs.lineHeight === 'normal' || !px(cs.lineHeight) ? fontSize * 1.2 : px(cs.lineHeight);
  const color = TRANSPARENT.test(cs.color) && inherited ? inherited : cs.color;
  const caret = cs.caretColor && cs.caretColor !== 'auto' && !TRANSPARENT.test(cs.caretColor) ? cs.caretColor : color;
  return {
    fontFamily: cs.fontFamily,
    fontSize,
    fontWeight: cs.fontWeight,
    lineHeight,
    color,
    caret,
    selection: selection?.backgroundColor && !TRANSPARENT.test(selection.backgroundColor) ? selection.backgroundColor : '',
    selectionColor: selection?.color && !TRANSPARENT.test(selection.color) ? selection.color : '',
    padding: [
      px(cs.paddingTop) + px(cs.borderTopWidth),
      px(cs.paddingRight) + px(cs.borderRightWidth),
      px(cs.paddingBottom) + px(cs.borderBottomWidth),
      px(cs.paddingLeft) + px(cs.borderLeftWidth),
    ],
    minHeight: px(cs.minHeight),
    maxHeight: cs.maxHeight === 'none' ? 0 : px(cs.maxHeight),
  };
}

export function sameRect(a: NativeRect | null, b: NativeRect): boolean {
  return !!a && Math.abs(a.x - b.x) < 0.5 && Math.abs(a.y - b.y) < 0.5 && Math.abs(a.w - b.w) < 0.5 && Math.abs(a.h - b.h) < 0.5;
}

/** Смещение в символах (как у GTK) → в единицах UTF-16 (как у строк JS), и обратно. */
export function charsToUtf16(text: string, chars: number): number {
  let units = 0;
  let n = 0;
  for (const ch of text) {
    if (n >= chars) break;
    units += ch.length;
    n++;
  }
  return units;
}

export function utf16ToChars(text: string, units: number): number {
  return Array.from(text.slice(0, units)).length;
}

export interface ExpandStack {
  value: string;
  current: Range;
  prev: Range[];
}

/** Шаг Ctrl+W / Ctrl+Shift+W (как `stepSelection` для полей страницы), диапазоны в UTF-16. */
export function expandStep(stack: ExpandStack | null, text: string, s: number, e: number, shrink: boolean): { stack: ExpandStack; next: Range | null } {
  let st = stack;
  if (!st || st.value !== text || st.current[0] !== s || st.current[1] !== e) st = { value: text, current: [s, e], prev: [] };
  let next: Range | null;
  if (shrink) next = st.prev.pop() ?? null;
  else {
    const r = expandSelection(text, s, e);
    next = r[0] === s && r[1] === e ? null : r;
    if (next) st.prev.push([s, e]);
  }
  if (next) st.current = next;
  return { stack: st, next };
}

/** Перекрыта ли точка места поля чем-то поверх (диалог, меню, просмотр картинки): тогда поле прячется. */
export function coveredAt(el: Element, hit: Element | null): boolean {
  if (!hit) return true;
  return !(hit === el || el.contains(hit) || hit.contains(el));
}

/** Точки проверки перекрытия: центр и углы с отступом — меню может закрыть и край поля. */
export function probePoints(r: NativeRect, inset = 4): [number, number][] {
  const dx = Math.min(inset, r.w / 2);
  const dy = Math.min(inset, r.h / 2);
  const [l, t, rt, b] = [r.x + dx, r.y + dy, r.x + r.w - dx, r.y + r.h - dy];
  return [[r.x + r.w / 2, r.y + r.h / 2], [l, t], [rt, t], [l, b], [rt, b]];
}

const fields = new Map<string, NativeField>();
let serial = 0;
let last: NativeField | null = null;

/** Поле поверх `<textarea>` композера. */
export class NativeField {
  private rect: NativeRect | null = null;
  private style = '';
  private shown = true;
  private flags = { disabled: false, canSendEmpty: false };
  private expand: ExpandStack | null = null;
  private timer = 0;
  private ro: ResizeObserver | null = null;
  private closed = false;
  private readonly onResize = () => this.sync();

  private constructor(
    readonly id: string,
    private readonly el: HTMLTextAreaElement,
    private readonly ev: NativeEvents,
    private readonly invoke: Invoke,
  ) {}

  /** Есть ли в этом окне нативное поле (окно S.L.V.S. на Linux); null — остаётся <textarea>. */
  static async open(el: HTMLTextAreaElement, ev: NativeEvents): Promise<NativeField | null> {
    const invoke = invoker();
    if (!invoke) return null;
    const f = new NativeField(`c${++serial}`, el, ev, invoke);
    const rect = f.measure();
    const style = f.readStyle();
    try {
      const ok = await invoke('composer', { op: { op: 'open', id: f.id, rect: rect ?? { x: 0, y: 0, w: 0, h: 0 }, style, text: '' } });
      if (ok !== true) return null;
    } catch {
      return null;
    }
    f.rect = rect;
    f.style = JSON.stringify(style);
    fields.set(f.id, f);
    last = f;
    f.ro = typeof ResizeObserver === 'function' ? new ResizeObserver(f.onResize) : null;
    f.ro?.observe(el);
    f.ro?.observe(document.documentElement);
    window.addEventListener('resize', f.onResize);
    // Место могло сдвинуться и без смены размера (панель, вложения, диалог поверх) — раз в 250 мс.
    f.timer = window.setInterval(() => f.sync(), 250);
    f.sync();
    return f;
  }

  private send(op: Record<string, unknown>): Promise<unknown> {
    if (this.closed) return Promise.resolve(null);
    return this.invoke('composer', { op: { ...op, id: this.id } }).catch(() => null);
  }

  private measure(): NativeRect | null {
    const r = this.el.getBoundingClientRect();
    if (!this.el.isConnected || r.width < 2 || r.height < 2) return null;
    return { x: r.left, y: r.top, w: r.width, h: r.height };
  }

  private readStyle(): NativeStyle {
    const sel = getComputedStyle(this.el, '::selection');
    const box = this.el.parentElement;
    return styleOf(getComputedStyle(this.el), { backgroundColor: sel.backgroundColor, color: sel.color }, box ? getComputedStyle(box).color : '');
  }

  /** Место, вид и видимость — окну, если что-то изменилось. */
  sync(): void {
    if (this.closed) return;
    const rect = this.measure();
    let visible = !!rect && document.visibilityState !== 'hidden';
    if (rect && visible) visible = !probePoints(rect).some(([x, y]) => coveredAt(this.el, document.elementFromPoint(x, y)));
    const style = this.readStyle();
    const key = JSON.stringify(style);
    const op: Record<string, unknown> = { op: 'update' };
    let changed = false;
    if (rect && !sameRect(this.rect, rect)) {
      op.rect = rect;
      this.rect = rect;
      changed = true;
    }
    if (visible !== this.shown) {
      op.visible = visible;
      this.shown = visible;
      changed = true;
    }
    if (key !== this.style) {
      op.style = style;
      this.style = key;
      changed = true;
    }
    if (changed) void this.send(op);
  }

  handle(m: Msg): void {
    switch (m.t) {
      case 'empty':
        this.el.classList.toggle('filled', m.v === false);
        this.ev.empty(m.v !== false);
        this.ev.change?.();
        break;
      case 'typing':
        this.ev.change?.();
        break;
      case 'submit':
        this.ev.submit(m.text ?? '');
        break;
      case 'height':
        if (typeof m.v === 'number' && m.v > 0) {
          this.el.style.height = `${Math.round(m.v)}px`;
          this.sync();
        }
        break;
      case 'focus':
        this.el.closest('.composer-box')?.classList.toggle('native-focus', m.v === true);
        if (m.v === true) {
          last = this;
          // Фокус в нативном поле мимо DOM (onFocus у .claude не сработает) — шапка чата видна, как при
          // фокусе обычного поля (класс .reading у .claude, см. setReadingMode в components/claude-panel/layout.ts).
          this.el.closest('.claude')?.classList.remove('reading');
        }
        break;
      case 'press':
        // Щелчок в поле — для страницы щелчок по <textarea>: открытые меню закрываются, как раньше.
        this.el.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
        this.el.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }));
        break;
      case 'paste':
        this.ev.paste();
        break;
      case 'drop':
        if (m.uris) this.ev.drop(m.uris);
        break;
      case 'expand': {
        const text = m.text ?? '';
        const s = charsToUtf16(text, m.start ?? 0);
        const e = charsToUtf16(text, m.end ?? 0);
        const r = expandStep(this.expand, text, s, e, !!m.shrink);
        this.expand = r.stack;
        if (r.next) void this.send({ op: 'select', start: utf16ToChars(text, r.next[0]), end: utf16ToChars(text, r.next[1]), text });
        break;
      }
      case 'key':
        if (m.key === 'ArrowUp') this.ev.key?.('ArrowUp');
        else if (m.key === 'Escape' && !this.ev.key?.('Escape')) document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', code: 'Escape', bubbles: true }));
        break;
    }
  }

  setText(text: string): void {
    void this.send({ op: 'setText', text });
  }

  /** Вернуть неотправленный текст, если человек ещё не начал новый. */
  restore(text: string): void {
    void this.send({ op: 'restore', text });
  }

  insert(text: string): void {
    void this.send({ op: 'insert', text });
  }

  /** Текст поля (кнопка «Отправить»); поле очищается. */
  async take(): Promise<string> {
    const v = await this.send({ op: 'take' });
    return typeof v === 'string' ? v : '';
  }

  /** Текст поля без очистки (черновик). */
  async text(): Promise<string> {
    const v = await this.send({ op: 'text' });
    return typeof v === 'string' ? v : '';
  }

  focus(): void {
    void this.send({ op: 'focus' });
  }

  setFlags(disabled: boolean, canSendEmpty: boolean): void {
    if (this.flags.disabled === disabled && this.flags.canSendEmpty === canSendEmpty) return;
    this.flags = { disabled, canSendEmpty };
    void this.send({ op: 'update', disabled, canSendEmpty });
  }

  /** Убрать поле; ответ — его последний текст (черновик). */
  close(): Promise<string> {
    if (this.closed) return Promise.resolve('');
    const text = this.send({ op: 'close' }).then((v) => (typeof v === 'string' ? v : ''));
    this.closed = true;
    fields.delete(this.id);
    if (last === this) last = [...fields.values()].pop() ?? null;
    window.clearInterval(this.timer);
    this.ro?.disconnect();
    window.removeEventListener('resize', this.onResize);
    this.el.closest('.composer-box')?.classList.remove('native-focus');
    return text;
  }
}

/**
 * Событие окна `window.__slvsNative({id, t, …})`. `typing` — в поле печатают (окно шлёт не чаще раза в
 * 200 мс): та же пауза анимаций и отложенных обновлений, что у нажатий в <textarea> (typing.ts).
 */
export function dispatchNative(m: Msg): void {
  if (m.t === 'typing') noteTyping();
  fields.get(m.id)?.handle(m);
}

if (typeof window !== 'undefined') {
  const w = window as unknown as Record<string, unknown>;
  w.__slvsNative = dispatchNative;
  // Для bench/wk_typing.py и bench/wk_native.py: последнее поле в фокусе.
  w.__slvsNativeComposer = {
    active: () => !!last,
    setText: (t: string) => last?.setText(t),
    focus: () => last?.focus(),
    /** Забрать текст поля (поле очищается). */
    take: () => last?.take() ?? Promise.resolve(''),
    /** Текст поля без очистки. */
    text: () => last?.text() ?? Promise.resolve(''),
  };
}
