import type { ProjectInfo, TaskSummary, WorkTask } from '../../shared/types.ts';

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
      label: 'Взять в работу',
      hint: 'Разбор, ветки, заметка и «План работ»',
      // Процесс (ветки, заметка, «План работ», без правок кода) — в промпте чата на сервере
      // (`projects.rs`, INTAKE): кнопка и та же просьба словами делают одно и то же.
      text: `Возьми в работу задачу #${id}.`,
    });
  }
  actions.push({
    key: 'status',
    label: 'Что осталось?',
    hint: 'Проверить ветки, правки и заметку',
    text: `Проверь текущее состояние задачи #${id}: ветки, незакоммиченные изменения, заметку и статус в Redmine. Что осталось сделать до готовности? Ничего не меняй.`,
  });
  if (task.readiness.next) {
    actions.push({
      key: 'next',
      label: 'Следующий шаг',
      hint: task.readiness.next,
      text: `Сделай следующий шаг по задаче #${id}: «${task.readiness.next}».`,
    });
  }
  if (task.note) {
    actions.push({
      key: 'note',
      label: 'Обновить заметку',
      hint: 'Что сделано, коммиты, статус',
      text: `Обнови заметку задачи #${id} в Obsidian по obsidian-change-log: «Что сделано», «Коммиты», статус и строку в «Плане работ».`,
    });
  }
  if (task.branches.length) {
    actions.push(
      {
        key: 'checks',
        label: 'Проверки',
        hint: 'typecheck, lint, тесты',
        text: `Запусти проверки (typecheck, lint, тесты) в репозиториях задачи #${id} и коротко сообщи результат. Без моего согласия ничего не исправляй.`,
      },
      {
        key: 'mr',
        label: 'Описание MR',
        hint: 'Текст для каждого репозитория',
        text: `Подготовь описание MR по задаче #${id} для каждого затронутого репозитория: что сделано, как проверить, ссылка на Redmine. Выведи текст, ничего не публикуй.`,
      },
    );
  }
  return actions;
}

export const generalActions: QuickAction[] = [
  {
    key: 'overview',
    label: 'Сводка на сегодня',
    hint: 'Redmine + «План работ»',
    text: 'Пройдись по моим открытым задачам в Redmine и «Плану работ» в Obsidian: что в каком состоянии и с чего лучше начать сегодня? Ничего не меняй.',
  },
  {
    key: 'repos',
    label: 'Состояние репозиториев',
    hint: 'Ветки и незакоммиченные правки',
    text: 'Посмотри все репозитории проекта: какие ветки открыты, где есть незакоммиченные или незапушенные изменения и к каким задачам они относятся. Ничего не меняй.',
  },
];

// ---------- рабочие проекты ----------

/** Чем задача названа для Claude: «задача #12 доски», «задача доски agtx …», «issue #12», «баг №3». */
export function workTaskRef(task: WorkTask): string {
  if (task.board) return `задачу #${task.board.number} доски проекта «${task.title}»`;
  if (task.agtx) return `задачу доски agtx «${task.title}» (${task.agtx.id})`;
  if (task.pr) return `PR #${task.pr.number} «${task.title}»`;
  if (task.issue) return `issue #${task.issue.number} «${task.title}»`;
  if (task.bug) return `баг №${task.bug.number} из реестра «${task.title}»`;
  return `задачу «${task.title}» (заметка ${task.note?.relPath ?? ''})`;
}

export function workGeneralActions(project: ProjectInfo): QuickAction[] {
  const f = project.features;
  const sources = [f.github && 'GitHub issues и PR', f.board && 'доску проекта', f.bugs && 'реестр багов', f.notes && 'заметки в Obsidian']
    .filter(Boolean)
    .join(', ');
  const actions: QuickAction[] = [
    {
      key: 'overview',
      label: 'Сводка по проекту',
      hint: sources || 'Репозитории и ветки',
      text: `Пройдись по проекту ${project.name}${sources ? `: ${sources}` : ''}. Что в каком состоянии и с чего лучше начать? Ничего не меняй.`,
    },
    {
      key: 'repos',
      label: 'Состояние репозиториев',
      hint: 'Ветки и незакоммиченные правки',
      text: `Посмотри репозитории проекта ${project.name}: открытые ветки, незакоммиченные и незапушенные изменения. Ничего не меняй.`,
    },
  ];
  if (f.board) {
    actions.push({
      key: 'board',
      label: 'Разобрать доску',
      hint: 'Кто застрял и ждёт ответа',
      text: 'Посмотри доску проекта (list_tasks, get_notifications): какие задачи стоят, какой агент ждёт ответа, что можно продвинуть. Ничего не двигай без моего согласия.',
    });
  }
  if (f.bugs) {
    actions.push({
      key: 'bugs',
      label: 'Разобрать реестр багов',
      hint: 'Порядок и срочность',
      text: `Пройдись по открытым багам в ${f.bugs}: сгруппируй по сервисам и срочности и предложи порядок работы. Ничего не меняй.`,
    });
  }
  return actions;
}

export function workTaskActions(project: ProjectInfo, task: WorkTask): QuickAction[] {
  const ref = workTaskRef(task);
  const actions: QuickAction[] = [
    {
      key: 'analyze',
      label: 'Разобрать',
      hint: 'Код, план, риски',
      text: `Разбери ${ref}: прочитай описание, найди затронутый код и предложи план. Код пока не меняй.`,
    },
  ];
  if (task.bug) {
    actions.push({
      key: 'fix',
      label: 'Починить баг',
      hint: 'Воспроизвести, исправить, обновить реестр',
      text: `Почини ${ref}: воспроизведи, исправь, прогони проверки сервиса и обнови строку бага в реестре (статус и коммит). Без моего согласия не пушь.`,
    });
  }
  // Баги и заметки у проекта с доской уже перенесены на неё; «На доску» — только для issue и PR GitHub.
  if (project.features.board && (task.source === 'issue' || task.source === 'pr') && !task.agtx && !task.board && task.stage !== 'done') {
    actions.push({
      key: 'to-board',
      label: 'На доску',
      hint: 'Завести задачу для агента',
      text: `Заведи ${ref} на доску этого проекта (create_task): понятное описание и критерии готовности. Не запускай её.`,
    });
  }
  if (task.board) {
    actions.push({
      key: 'agent',
      label: 'Что с агентом?',
      hint: 'get_task и вывод агента',
      text: `Посмотри ${ref} (get_task, read_task_output): что делает агент, не ждёт ли он ответа и что делать дальше. Ничего не двигай.`,
    });
  }
  if (task.branches.length) {
    actions.push({
      key: 'checks',
      label: 'Проверки',
      hint: 'Как описано в CLAUDE.md',
      text: `Запусти проверки проекта (как описано в CLAUDE.md) для ветки ${task.branches[0].branch} и коротко сообщи результат. Без моего согласия ничего не исправляй.`,
    });
    if (project.features.github && !task.pr && !task.board) {
      actions.push({
        key: 'pr',
        label: 'Описание PR',
        hint: 'Текст, без публикации',
        text: `Подготовь описание PR для ${ref}: что сделано, как проверить. Выведи текст, ничего не публикуй.`,
      });
    }
  }
  return actions;
}
