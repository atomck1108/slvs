// Тексты полосы защиты от петли (`SessionState.loopAlert`, desk-claude/src/loop_guard.rs).
import type { LoopAlert } from '../../shared/types.ts';
import { t, tMap } from './i18n/index.ts';

const KIND: Record<LoopAlert['kind'], string> = tMap({
  tool: 'board.loop.kind.tool',
  text: 'board.loop.kind.text',
  empty: 'board.loop.kind.empty',
});

/** Главная строка полосы. */
export function loopTitle(a: LoopAlert): string {
  return t('board.loop.title', { count: a.count });
}

/** Подробности: что повторяется, прерван ли ход, что с записью на доску. */
export function loopDetail(a: LoopAlert, running: boolean): string {
  const parts = [`${KIND[a.kind]}: ${a.what}`];
  if (a.interrupted) parts.push(t('board.loop.interrupted'));
  else if (a.autoInterruptAt > 0 && running) parts.push(t('board.loop.autoInterrupt', { n: a.autoInterruptAt }));
  parts.push(t('board.loop.boardBlocked'));
  return parts.join(' · ');
}
