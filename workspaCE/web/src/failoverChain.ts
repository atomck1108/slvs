/** Цепочки переключения моделей (`Failover.tsx`): группы и перестановка без React. */

export interface GroupOption {
  value: string;
  label: string;
  /** Подпись в списке цепочки (короткая). */
  short: string;
  sub?: string;
}

/** Группы цепочки: раскрываются в модели маршрута из списка CLIProxy. */
export const GROUPS: GroupOption[] = [
  { value: 'claude/*', label: 'Подписка Claude — все модели', short: 'Claude (подписка)', sub: 'claude-* без префикса маршрута' },
  { value: 'bothub/*', label: 'BotHub — все модели', short: 'BotHub (все, платно)', sub: 'до 10 новейших; оплата по факту — эта позиция в цепочке и есть согласие' },
  { value: 'cursor/*', label: 'Cursor — все модели', short: 'Cursor (все)', sub: 'квота Cursor; 10 новейших, сначала того же семейства' },
  { value: 'apikey-fan/*', label: 'APIKey Fan — все модели', short: 'APIKey Fan (ключ)', sub: 'apikey-fan/… — ключ API, не подписка; баланс ключа' },
  { value: '*', label: 'Другие провайдеры с ключами', short: 'Другие провайдеры', sub: 'GPT, Gemini и т. п. из CLIProxy' },
];

/** Запись цепочки — BotHub: группа `bothub/*` или модель `bothub/<id>`. */
export function isBothubEntry(id: string): boolean {
  return id.toLowerCase().startsWith('bothub/');
}

/** Цепочка без BotHub, пока он не настроен (`/api/status` → `bothub`): встроенная `bothub/*` не видна. */
export function visibleChain(chain: string[], bothub: boolean): string[] {
  return bothub ? chain : chain.filter((id) => !isBothubEntry(id));
}

export function groupLabel(id: string): string | null {
  return GROUPS.find((g) => g.value === id)?.short ?? null;
}

/** Переставить элемент списка: из `from` на место `to`. */
export function moveItem<T>(list: T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length) return list;
  const next = [...list];
  const [x] = next.splice(from, 1);
  next.splice(to, 0, x);
  return next;
}


/** Сколько моделей провайдера показывать в раскрытой цепочке, пока не нажато «показать все». */
export const GROUP_SHOWN = 10;

/** Провайдер модели для группировки раскрытой цепочки: префикс маршрута или подписка Claude. */
export function providerKey(id: string): string {
  const slash = id.indexOf('/');
  if (slash > 0) return id.slice(0, slash);
  return /^(claude|opus|sonnet|haiku)/.test(id) ? 'claude' : 'other';
}

const PROVIDER_LABEL: Record<string, string> = {
  claude: 'Claude (подписка)',
  cursor: 'Cursor',
  bothub: 'BotHub',
  'apikey-fan': 'APIKey Fan',
  other: 'Другие',
};

export function providerLabel(key: string): string {
  return PROVIDER_LABEL[key] ?? key;
}

export interface ProviderGroup<T> {
  key: string;
  label: string;
  /** Первые `limit` моделей подряд идущего провайдера (в порядке цепочки). */
  shown: T[];
  /** Остальные — под «показать все». */
  hidden: T[];
  /** Сколько из всех годится сейчас. */
  available: number;
}

/** Раскрытую цепочку — в группы подряд идущих моделей одного провайдера, по `limit` на виду. */
export function groupByProvider<T extends { id: string; reason: string | null }>(list: T[], limit = GROUP_SHOWN): ProviderGroup<T>[] {
  const runs: { key: string; items: T[] }[] = [];
  for (const m of list) {
    const key = providerKey(m.id);
    const last = runs[runs.length - 1];
    if (last && last.key === key) last.items.push(m);
    else runs.push({ key, items: [m] });
  }
  return runs.map(({ key, items }) => ({
    key,
    label: providerLabel(key),
    shown: items.slice(0, limit),
    hidden: items.slice(limit),
    available: items.filter((m) => !m.reason).length,
  }));
}

/** Сколько моделей провайдера всего в списке CLIProxy (для «10 из 214»). */
export function providerTotals(models: { id: string }[] | undefined): Record<string, number> {
  const out: Record<string, number> = {};
  for (const m of models ?? []) {
    const k = providerKey(m.id);
    out[k] = (out[k] ?? 0) + 1;
  }
  return out;
}

/** Пропущенные модели раскрытой цепочки по причинам: «оплата по факту … — 10», чтобы причина была
 *  видна не только во всплывающей подсказке. Порядок — как в цепочке. */
export function skipReasons(list: { id: string; reason: string | null }[]): { reason: string; ids: string[] }[] {
  const out: { reason: string; ids: string[] }[] = [];
  for (const m of list) {
    if (!m.reason) continue;
    const r = out.find((x) => x.reason === m.reason);
    if (r) r.ids.push(m.id);
    else out.push({ reason: m.reason, ids: [m.id] });
  }
  return out;
}

/** Роли, у которых BotHub в цепочке пропускается: цепочка встроенная (согласия нет), а
 *  `router.allowPaid` выключен — ловушка «поставил BotHub, а он молчит». */
export function paidTrap(view: { allowPaid: boolean; chains: { role: string; hasBothub?: boolean; paidConsent?: boolean }[] }): string[] {
  if (view.allowPaid) return [];
  return view.chains.filter((c) => c.hasBothub && !c.paidConsent).map((c) => c.role);
}
