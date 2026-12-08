// Счётчики страницы задач — те же правила, что у доски (тест: boardColumns.test.ts).
import type { WorkTask } from '../../shared/types.ts';

/**
 * «Ждут тебя» — агент доски ждёт решения; «в работе» — Planning, Running, Review (у задач доски —
 * не замороженные; заметки не считаются); «новых» — Backlog и новые задачи без заметок;
 * заметки — отдельно.
 */
export function workCounts(tasks: WorkTask[]) {
  const notNote = tasks.filter((t) => t.source !== 'note');
  // Done не ждёт решения, даже если на задаче остался старый blocked (запоздалый автопереход).
  const blocked = notNote.filter((t) => t.stage !== 'done' && (t.board?.phase ?? t.agtx?.phaseStatus) === 'blocked');
  const active = notNote.filter(
    (t) => t.stage !== 'done' && t.stage !== 'new' && !blocked.includes(t) && !t.board?.frozen && (t.board ? true : Boolean(t.readiness.next)),
  );
  const fresh = notNote.filter((t) => t.stage === 'new');
  return { blocked, active, fresh, notes: tasks.length - notNote.length };
}
