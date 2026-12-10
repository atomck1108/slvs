import type { ProjectInfo, TaskSummary, WorkTask } from '../../shared/types.ts';
import { t } from './i18n/index.ts';

export interface QuickAction {
  key: string;
  label: string;
  hint: string;
  text: string;
}

// Формулировки опираются на процессы из памяти Claude (task-intake-workflow, obsidian-change-log).
export function taskActions(task: TaskSummary): QuickAction[] {
  const id = task.id;
  const actions: QuickAction[] = [];
  if (!task.note) {
    actions.push({
      key: 'intake',
      label: t('board.prompt.intake.label'),
      hint: t('board.prompt.intake.hint'),
      // Процесс (ветки, заметка, «План работ», без правок кода) — в промпте чата на сервере
      // (`projects.rs`, INTAKE): кнопка и та же просьба словами делают одно и то же.
      text: t('board.prompt.intake.text', { id }),
    });
  }
  actions.push({
    key: 'status',
    label: t('board.prompt.status.label'),
    hint: t('board.prompt.status.hint'),
    text: t('board.prompt.status.text', { id }),
  });
  if (task.readiness.next) {
    actions.push({
      key: 'next',
      label: t('board.prompt.next.label'),
      hint: task.readiness.next,
      text: t('board.prompt.next.text', { id, step: task.readiness.next }),
    });
  }
  if (task.note) {
    actions.push({
      key: 'note',
      label: t('board.prompt.note.label'),
      hint: t('board.prompt.note.hint'),
      text: t('board.prompt.note.text', { id }),
    });
  }
  if (task.branches.length) {
    actions.push(
      {
        key: 'checks',
        label: t('board.prompt.checks.label'),
        hint: t('board.prompt.checks.hint'),
        text: t('board.prompt.checks.text', { id }),
      },
      {
        key: 'mr',
        label: t('board.prompt.mr.label'),
        hint: t('board.prompt.mr.hint'),
        text: t('board.prompt.mr.text', { id }),
      },
    );
  }
  return actions;
}

// ---------- рабочие проекты ----------

/** Чем задача названа для Claude: «задача #12 доски», «задача доски agtx …», «issue #12», «баг №3». */
export function workTaskRef(task: WorkTask): string {
  if (task.board) return t('board.prompt.ref.board', { n: task.board.number, title: task.title });
  if (task.agtx) return t('board.prompt.ref.agtx', { title: task.title, id: task.agtx.id });
  if (task.pr) return t('board.prompt.ref.pr', { n: task.pr.number, title: task.title });
  if (task.issue) return t('board.prompt.ref.issue', { n: task.issue.number, title: task.title });
  if (task.bug) return t('board.prompt.ref.bug', { n: task.bug.number, title: task.title });
  return t('board.prompt.ref.note', { title: task.title, path: task.note?.relPath ?? '' });
}

export function workTaskActions(project: ProjectInfo, task: WorkTask): QuickAction[] {
  const ref = workTaskRef(task);
  const actions: QuickAction[] = [
    {
      key: 'analyze',
      label: t('board.prompt.analyze.label'),
      hint: t('board.prompt.analyze.hint'),
      text: t('board.prompt.analyze.text', { ref }),
    },
  ];
  if (task.bug) {
    actions.push({
      key: 'fix',
      label: t('board.prompt.fix.label'),
      hint: t('board.prompt.fix.hint'),
      text: t('board.prompt.fix.text', { ref }),
    });
  }
  // Баги и заметки у проекта с доской уже перенесены на неё; «На доску» — только для issue и PR GitHub.
  if (project.features.board && (task.source === 'issue' || task.source === 'pr') && !task.agtx && !task.board && task.stage !== 'done') {
    actions.push({
      key: 'to-board',
      label: t('board.prompt.toBoard.label'),
      hint: t('board.prompt.toBoard.hint'),
      text: t('board.prompt.toBoard.text', { ref }),
    });
  }
  if (task.board) {
    actions.push({
      key: 'agent',
      label: t('board.prompt.agent.label'),
      hint: t('board.prompt.agent.hint'),
      text: t('board.prompt.agent.text', { ref }),
    });
  }
  if (task.branches.length) {
    actions.push({
      key: 'checks',
      label: t('board.prompt.projChecks.label'),
      hint: t('board.prompt.projChecks.hint'),
      text: t('board.prompt.projChecks.text', { branch: task.branches[0].branch }),
    });
    if (project.features.github && !task.pr && !task.board) {
      actions.push({
        key: 'pr',
        label: t('board.prompt.pr.label'),
        hint: t('board.prompt.pr.hint'),
        text: t('board.prompt.pr.text', { ref }),
      });
    }
  }
  return actions;
}
