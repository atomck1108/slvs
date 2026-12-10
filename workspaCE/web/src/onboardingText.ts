/**
 * Мастер первого запуска (`components/Onboarding.tsx`) и пустые состояния, ведущие дальше (нет проектов,
 * пустая доска, пустой чат куратора): когда показывать мастер и все их тексты — целыми строками, без
 * склейки в JSX (интерфейс будут переводить).
 */

import { t, tMap } from './i18n/index.ts';

/** Адрес мастера: служебный раздел настроек, открывается и из вкладки «Первый запуск». */
export const WIZARD_HASH = '#/p/_welcome/settings';
export const WIZARD_SECTION = '_welcome';

/** `GET /api/onboarding`: пройден ли мастер и сколько проектов завёл пользователь (без заглушки главного проекта). */
export type OnboardingState = { done: boolean; projects: number };

/**
 * Открыть ли мастер самому при загрузке панели: пока не загружено — нет; пройден или пропущен
 * (флаг `onboarding.done` в конфиге панели) — нет; свои проекты уже есть (обновились со старой
 * версии) — нет. Заглушку главного проекта чистого профиля сервер не считает.
 */
export function shouldOpenWizard(s: OnboardingState | null | undefined): boolean {
  if (!s) return false;
  return !s.done && s.projects === 0;
}

export type WizardStep = 'tools' | 'access' | 'project' | 'curator';
export const WIZARD_STEPS: readonly WizardStep[] = ['tools', 'access', 'project', 'curator'];

/**
 * Тексты читаются через геттеры: язык меняется на лету, а модуль грузится один раз (значения не замерзают).
 * Имена и форма объекта прежние.
 */
export const WIZARD = {
  get title() {
    return t('setup.wizard.title');
  },
  get intro() {
    return t('setup.wizard.intro');
  },
  stepLabel: tMap({
    tools: 'setup.wizard.step.tools',
    access: 'setup.wizard.step.access',
    project: 'setup.wizard.step.project',
    curator: 'setup.wizard.step.curator',
  }) satisfies Record<WizardStep, string>,
  get back() {
    return t('setup.wizard.back');
  },
  get next() {
    return t('setup.wizard.next');
  },
  get skipStep() {
    return t('setup.wizard.skipStep');
  },
  get skipAll() {
    return t('setup.wizard.skipAll');
  },
  get finish() {
    return t('setup.wizard.finish');
  },
  get saveError() {
    return t('setup.wizard.saveError');
  },

  tools: {
    get lead() {
      return t('setup.wizard.tools.lead');
    },
  },

  access: {
    get lead() {
      return t('setup.wizard.access.lead');
    },
    get subscriptionTitle() {
      return t('setup.wizard.access.subscriptionTitle');
    },
    get subscriptionSteps() {
      return [t('setup.wizard.access.step1'), t('setup.wizard.access.step2'), t('setup.wizard.access.step3')];
    },
    get subscriptionOk() {
      return t('setup.wizard.access.subscriptionOk');
    },
    get subscriptionMissing() {
      return t('setup.wizard.access.subscriptionMissing');
    },
    get claudeMissing() {
      return t('setup.wizard.access.claudeMissing');
    },
    get check() {
      return t('setup.wizard.access.check');
    },
    get proxyTitle() {
      return t('setup.wizard.access.proxyTitle');
    },
    get proxyText() {
      return t('setup.wizard.access.proxyText');
    },
    get proxyOk() {
      return t('setup.wizard.access.proxyOk');
    },
    get proxyMissing() {
      return t('setup.wizard.access.proxyMissing');
    },
    get proxyLink() {
      return t('setup.wizard.access.proxyLink');
    },
    get proxyReturn() {
      return t('setup.wizard.access.proxyReturn');
    },
  },

  project: {
    get lead() {
      return t('setup.wizard.project.lead');
    },
    created: (name: string) => t('setup.wizard.project.created', { name }),
  },

  curator: {
    get lead() {
      return t('setup.wizard.curator.lead');
    },
    get points() {
      return [t('setup.wizard.curator.p1'), t('setup.wizard.curator.p2'), t('setup.wizard.curator.p3'), t('setup.wizard.curator.p4')];
    },
    get open() {
      return t('setup.wizard.curator.open');
    },
    get noProject() {
      return t('setup.wizard.curator.noProject');
    },
    get toProject() {
      return t('setup.wizard.curator.toProject');
    },
    get noBoard() {
      return t('setup.wizard.curator.noBoard');
    },
    get draft() {
      return t('setup.wizard.curator.draft');
    },
  },
};

/** Пустые состояния: что делать дальше. */
export const EMPTY = {
  get noProjects() {
    return t('setup.empty.noProjects');
  },
  get addProject() {
    return t('setup.empty.addProject');
  },
  get openWizard() {
    return t('setup.empty.openWizard');
  },
  get boardTitle() {
    return t('setup.empty.boardTitle');
  },
  get boardText() {
    return t('setup.empty.boardText');
  },
  get boardButton() {
    return t('setup.empty.boardButton');
  },
  get curatorExamplesTitle() {
    return t('setup.empty.examplesTitle');
  },
  get curatorExamples() {
    return [t('setup.empty.ex1'), t('setup.empty.ex2'), t('setup.empty.ex3')];
  },
};
