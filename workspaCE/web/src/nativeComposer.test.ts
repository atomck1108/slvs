// Тесты нативного поля ввода окна S.L.V.S. (nativeComposer.ts): `yarn test` (tsx, без тестового фреймворка).
import assert from 'node:assert/strict';
import { charsToUtf16, coveredAt, dispatchNative, expandStep, probePoints, sameRect, styleOf, utf16ToChars } from './nativeComposer.ts';
import { typingNow } from './typing.ts';

let failed = 0;
function test(name: string, fn: () => void): void {
  try {
    fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}\n${e instanceof Error ? e.message : String(e)}`);
  }
}

const cs = {
  fontFamily: 'Inter, sans-serif',
  fontSize: '14px',
  fontWeight: '400',
  lineHeight: '20px',
  color: 'rgb(230, 230, 230)',
  caretColor: 'auto',
  paddingTop: '6px',
  paddingRight: '8px',
  paddingBottom: '6px',
  paddingLeft: '8px',
  borderTopWidth: '1px',
  borderRightWidth: '0px',
  borderBottomWidth: '1px',
  borderLeftWidth: '0px',
  minHeight: '32px',
  maxHeight: '220px',
};

test('стиль поля — из вычисленного стиля textarea', () => {
  const s = styleOf(cs, { backgroundColor: 'rgba(100, 100, 255, 0.3)', color: 'rgba(0, 0, 0, 0)' });
  assert.equal(s.caret, 'rgb(230, 230, 230)', 'каретка auto — цвет текста');
  assert.deepEqual(s.padding, [7, 8, 7, 8], 'отступ = padding + рамка');
  assert.equal(s.selectionColor, '', 'прозрачный цвет выделения не передаётся');
});

test('под нативным полем текст textarea прозрачен — цвет берётся у рамки композера', () => {
  const s = styleOf({ ...cs, color: 'rgba(0, 0, 0, 0)', caretColor: 'transparent', lineHeight: 'normal', maxHeight: 'none' }, undefined, 'rgb(1, 2, 3)');
  assert.equal(s.color, 'rgb(1, 2, 3)');
  assert.equal(s.caret, 'rgb(1, 2, 3)');
  assert.equal(s.lineHeight, 14 * 1.2);
  assert.equal(s.maxHeight, 0, 'без предела');
});

test('место поля: сдвиг меньше полупикселя — не изменение', () => {
  const r = { x: 10, y: 20, w: 300, h: 32 };
  assert.ok(sameRect(r, { x: 10.3, y: 19.8, w: 300.2, h: 32 }));
  assert.ok(!sameRect(r, { x: 10, y: 20, w: 300, h: 52 }));
  assert.ok(!sameRect(null, r));
});

test('смещения GTK (символы) ↔ JS (UTF-16): эмодзи и кириллица', () => {
  const t = 'а😀б';
  assert.equal(charsToUtf16(t, 0), 0);
  assert.equal(charsToUtf16(t, 2), 3);
  assert.equal(charsToUtf16(t, 3), 4);
  assert.equal(charsToUtf16(t, 10), 4);
  assert.equal(utf16ToChars(t, 3), 2);
  assert.equal(utf16ToChars(t, 4), 3);
});

test('Ctrl+W расширяет выделение, Ctrl+Shift+W возвращает прежнее', () => {
  const text = 'один два три';
  const a = expandStep(null, text, 5, 5, false);
  assert.deepEqual(a.next, [5, 8], 'слово под кареткой');
  const b = expandStep(a.stack, text, 5, 8, false);
  assert.ok(b.next && b.next[0] <= 5 && b.next[1] >= 8 && (b.next[0] < 5 || b.next[1] > 8), 'шире слова');
  const c = expandStep(b.stack, text, b.next![0], b.next![1], true);
  assert.deepEqual(c.next, [5, 8]);
  // Текст изменился — шаги заново.
  const d = expandStep(c.stack, 'другое', 0, 0, true);
  assert.equal(d.next, null);
});

test('перекрытие места: свой элемент — не перекрыто, чужой поверх — перекрыто', () => {
  const box = { contains: (n: unknown) => n === el };
  const el = { contains: (n: unknown) => n === el };
  const dialog = { contains: () => false };
  assert.ok(!coveredAt(el as unknown as Element, el as unknown as Element));
  assert.ok(!coveredAt(el as unknown as Element, box as unknown as Element), 'родитель поля (рамка) — не перекрытие');
  assert.ok(coveredAt(el as unknown as Element, dialog as unknown as Element));
  assert.ok(coveredAt(el as unknown as Element, null), 'вне окна');
});

test('перекрытие проверяется в центре и у углов', () => {
  const p = probePoints({ x: 100, y: 200, w: 300, h: 40 });
  assert.deepEqual(p[0], [250, 220]);
  for (const [x, y] of p) assert.ok(x > 100 && x < 400 && y > 200 && y < 240);
  // Узкое место: точки не выходят за него.
  for (const [x, y] of probePoints({ x: 0, y: 0, w: 4, h: 4 })) assert.ok(x >= 0 && x <= 4 && y >= 0 && y <= 4);
});

test('сигнал окна «печатают» — набор, как нажатие в <textarea>', () => {
  dispatchNative({ id: 'нет-такого', t: 'empty', v: true });
  assert.equal(typingNow(), false, 'другие события окна — не набор');
  dispatchNative({ id: 'нет-такого', t: 'typing' });
  assert.equal(typingNow(), true);
});

if (failed) {
  console.log(`\n${failed} FAILED`);
  process.exit(1);
}
