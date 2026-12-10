/**
 * Карточки Настроек одной таблицей: вкладка, группа, ключевые слова и куда ведёт ссылка.
 * Раскладка и поиск читают только её; тексты потом переводятся здесь же.
 */

import { t, tIn, tMap, type Key } from '../../i18n/index.ts';
import { PROBLEMS_TEXT } from '../../problemsText.ts';
import { WIZARD, WIZARD_SECTION } from '../../onboardingText.ts';

export type SettingsTab = 'basic' | 'advanced';

export interface SettingsCardInfo {
  /** Уникальный ключ записи. */
  id: string;
  title: string;
  tab: SettingsTab;
  /** Заголовок группы (на «Основном» групп нет). */
  group: string;
  /** Слова для поиска помимо заголовка. */
  keywords: string;
  /** Раздел `#/p/<проект>/settings`: `_name` — служебный, `project` — форма текущего проекта. */
  section: string;
}

export const TAB_TITLES = tMap<SettingsTab>({ basic: 'settings.tab.basic', advanced: 'settings.tab.advanced' });

/** Заголовок группы расширенных разделов. */
export const buildGroup = (): string => t('settings.group.build');

/** Порядок групп «Расширенного». */
export const advancedGroups = (): string[] => [
  t('settings.group.models'),
  t('settings.group.agents'),
  t('settings.group.quality'),
  t('settings.group.integrations'),
  t('settings.group.resources'),
  t('settings.group.spend'),
  buildGroup(),
];

const B = 'basic' as const;
const A = 'advanced' as const;

/** Запись таблицы: заголовок и группа следуют языку, ключевые слова — на обоих языках сразу (поиск работает на любом). */
function card(id: string, tab: SettingsTab, section: string, group: GroupKey | '', title: Key | (() => string), keywords: Key): SettingsCardInfo {
  return {
    id,
    tab,
    section,
    get title() {
      return typeof title === 'function' ? title() : t(title);
    },
    get group() {
      return group ? t(group) : '';
    },
    get keywords() {
      return `${tIn('ru', keywords)} ${tIn('en', keywords)}`;
    },
  };
}

type GroupKey = 'settings.group.models' | 'settings.group.agents' | 'settings.group.quality' | 'settings.group.integrations' | 'settings.group.resources' | 'settings.group.spend';

export const SETTINGS_CARDS: SettingsCardInfo[] = [
  card('projects', B, 'project', '', 'settings.card.projects', 'settings.kw.projects'),
  card('wizard', B, WIZARD_SECTION, '', () => WIZARD.title, 'settings.kw.wizard'),
  card('setup', B, '_setup', '', 'settings.card.setup', 'settings.kw.setup'),
  card('cliproxy', B, '_cliproxy', '', 'settings.card.cliproxy', 'settings.kw.cliproxy'),
  card('look', B, '_look', '', 'settings.card.look', 'settings.kw.look'),
  card('about', B, '_about', '', () => PROBLEMS_TEXT.aboutTitle, 'settings.kw.about'),

  card('failover', A, '_failover', 'settings.group.models', 'settings.card.failover', 'settings.kw.failover'),
  card('prices', A, '_prices', 'settings.group.models', 'settings.card.prices', 'settings.kw.prices'),
  card('agents', A, '_agents', 'settings.group.agents', 'settings.card.agents', 'settings.kw.agents'),
  card('chats', A, '_chats', 'settings.group.agents', 'settings.card.chats', 'settings.kw.chats'),
  card('project-board', A, 'project', 'settings.group.agents', 'settings.card.projectBoard', 'settings.kw.projectBoard'),
  card('project-quality', A, 'project', 'settings.group.quality', 'settings.card.projectQuality', 'settings.kw.projectQuality'),
  card('telegram', A, '_telegram', 'settings.group.integrations', () => 'Telegram', 'settings.kw.telegram'),
  card('project-integrations', A, 'project', 'settings.group.integrations', 'settings.card.projectIntegrations', 'settings.kw.projectIntegrations'),
  card('disk', A, '_disk', 'settings.group.resources', 'settings.card.disk', 'settings.kw.disk'),
  card('spend', A, '_spend', 'settings.group.spend', 'settings.card.spend', 'settings.kw.spend'),
  card('project-budget', A, 'project', 'settings.group.spend', 'settings.card.projectBudget', 'settings.kw.projectBudget'),
];

/** Запись поиска: все слова запроса должны встретиться в заголовке, группе или ключевых словах. */
export function filterCards(cards: SettingsCardInfo[], query: string): SettingsCardInfo[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return cards;
  return cards.filter((c) => {
    const hay = `${c.title} ${c.group} ${c.keywords}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** Группы вкладки в порядке показа: только те, где есть карточки. */
export function groupCards(cards: SettingsCardInfo[]): { group: string; cards: SettingsCardInfo[] }[] {
  const order = advancedGroups();
  for (const c of cards) if (!order.includes(c.group)) order.push(c.group);
  return order.map((group) => ({ group, cards: cards.filter((c) => c.group === group) })).filter((g) => g.cards.length > 0);
}
