// Тексты полосы защиты от петли (`SessionState.loopAlert`, desk-claude/src/loop_guard.rs).
import type { LoopAlert } from '../../shared/types.ts';

const KIND: Record<LoopAlert['kind'], string> = {
  tool: 'один и тот же вызов',
  text: 'один и тот же текст',
  empty: 'пустые результаты инструментов',
};

/** Главная строка полосы. */
export function loopTitle(a: LoopAlert): string {
  return `Модель повторяет одно и то же (${a.count} раз) — похоже, она не видит результаты инструментов`;
}

/** Подробности: что повторяется, прерван ли ход, что с записью на доску. */
export function loopDetail(a: LoopAlert, running: boolean): string {
  const parts = [`${KIND[a.kind]}: ${a.what}`];
  if (a.interrupted) parts.push('ход прерван защитой');
  else if (a.autoInterruptAt > 0 && running) parts.push(`прервётся сам на ${a.autoInterruptAt}-м повторе`);
  parts.push('запись на доску в этом ходе заблокирована');
  return parts.join(' · ');
}
