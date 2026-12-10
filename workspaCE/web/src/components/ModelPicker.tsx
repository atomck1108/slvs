import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, ReactNode } from 'react';
import { createPortal } from 'react-dom';
import type { ModelEntry, ModelsInfo, ModelUsageInfo } from '../../../shared/types.ts';
import { useApi, useDeskEvents, useLocalStorage } from '../api.ts';
import { refreshesModels } from '../modelsEvents.ts';
import { t, useLang } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';

export const PROVIDERS: Record<string, string> = {
  claude: 'Claude',
  // Ключ APIKeyFan: модели `apikey-fan/…` — свой маршрут, не подписка Claude.
  'apikey-fan': 'APIKey Fan',
  openai: 'OpenAI',
  gemini: 'Gemini',
  bothub: 'Bothub',
  cursor: 'Cursor',
  qwen: 'Qwen',
  grok: 'Grok',
  kimi: 'Kimi',
  get other() {
    return t('chat.models.other');
  },
};

const PROVIDER_ORDER = Object.keys(PROVIDERS);

export function providerLabel(provider: string): string {
  return PROVIDERS[provider] ?? provider;
}

/** Модели CLIProxy для проекта (список кэшируется сервером на минуту). */
/** `all` — весь список CLIProxy без отбора Cursor (для выбора быстрой модели нужны и мелкие). */
export function useModels(projectId: string, all = false) {
  // Провайдер исчерпан или ожил, CLIProxy перезапущен или подключён провайдер — список
  // обновляется сразу, без перезагрузки страницы.
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (refreshesModels(e)) setTick((t) => t + 1);
  });
  return useApi<ModelsInfo>(`/api/claude/models?project=${encodeURIComponent(projectId)}${all ? '&all=1' : ''}`, tick);
}

/** Выбранная модель для новых сессий проекта ('chat') или координатора доски ('board');
 * '' — из настроек (claude.model). */
export function useModelChoice(projectId: string, scope: 'chat' | 'board' = 'chat') {
  return useLocalStorage<string>(
    scope === 'chat' ? `desk.claudeModel.${projectId}` : `desk.boardModel.${projectId}`,
    '',
  );
}

/** Короткое имя модели для чипа: подпись из списка или id без даты на конце. */
export function shortModel(id: string, models: ModelEntry[] | undefined): string {
  const label = models?.find((m) => m.id === id)?.label;
  if (label) return label;
  return id.replace(/-\d{8}$/, '').replace(/^claude-/, '');
}

/** Провайдер по id, если модели нет в списке CLIProxy. */
export function guessProvider(id: string): string {
  const prefix = id.split('/')[0];
  if (id.includes('/') && PROVIDERS[prefix]) return prefix;
  if (/^(claude|opus|sonnet|haiku)/.test(id)) return 'claude';
  return 'other';
}

/** Группа «Другие»: чей это провайдер в CLIProxy (`owned_by`), чтобы модель не была безымянной. */
export function otherOwner(m: ModelEntry): string | null {
  return m.provider === 'other' && m.ownedBy ? m.ownedBy : null;
}

function optionTitle(m: ModelEntry): string {
  if (m.accounts.length) return t('chat.models.accounts', { list: m.accounts.join(', ') });
  if (m.source === 'config') return t('chat.models.fromConfig');
  if (m.source === 'alias') return t('chat.models.alias');
  return m.ownedBy ?? '';
}

/** Ключ «одной и той же» модели: claude-fable-5.2 и claude-fable-5-2, id с датой и без. */
function aliasKey(id: string): string {
  return id
    .toLowerCase()
    .replace(/\./g, '-')
    .replace(/-\d{8}$/, '')
    .replace(/-latest$/, '');
}

interface Row {
  model: ModelEntry;
  /** Другие id той же модели — выбираются отдельно, по «+N». */
  aliases: ModelEntry[];
}

/** Строки группы: дубли под одной строкой. Основной — рабочий, не алиас, без даты, покороче. */
function collapse(list: ModelEntry[]): Row[] {
  const byKey = new Map<string, ModelEntry[]>();
  for (const m of list) {
    const k = aliasKey(m.id);
    byKey.set(k, [...(byKey.get(k) ?? []), m]);
  }
  const score = (m: ModelEntry) =>
    (m.available ? 0 : 100) +
    (m.source === 'alias' ? 10 : 0) +
    (/\d{8}$/.test(m.id) ? 5 : 0) +
    (m.id.includes('.') ? 2 : 0);
  return [...byKey.values()].map((same) => {
    const sorted = [...same].sort((a, b) => score(a) - score(b) || a.id.length - b.id.length);
    return { model: sorted[0], aliases: sorted.slice(1) };
  });
}

function groupModels(models: ModelEntry[]): [string, ModelEntry[]][] {
  const groups = new Map<string, ModelEntry[]>();
  for (const m of models) groups.set(m.provider, [...(groups.get(m.provider) ?? []), m]);
  const rank = (p: string) => {
    const i = PROVIDER_ORDER.indexOf(p);
    return i < 0 ? PROVIDER_ORDER.length - 1 : i;
  };
  return [...groups.entries()].sort((a, b) => rank(a[0]) - rank(b[0]));
}

function matches(m: { id: string; label: string | null; provider: string }, q: string): boolean {
  if (!q) return true;
  return [m.id, m.label ?? '', m.provider, providerLabel(m.provider)].some((s) => s.toLowerCase().includes(q));
}

/** Пункт списка для клавиатуры. */
interface Item {
  value: string;
}

interface Placement {
  sheet: boolean;
  left: number;
  width: number;
  top?: number;
  bottom?: number;
  maxHeight: number;
}

const SHEET_WIDTH = 640;

function place(trigger: HTMLElement): Placement {
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  if (vw <= SHEET_WIDTH) return { sheet: true, left: 0, width: vw, bottom: 0, maxHeight: Math.round(vh * 0.85) };
  const r = trigger.getBoundingClientRect();
  const width = Math.min(440, vw - 16);
  const left = Math.max(8, Math.min(r.left, vw - width - 8));
  const below = vh - r.bottom - 12;
  const above = r.top - 12;
  if (below >= 360 || below >= above)
    return { sheet: false, left, width, top: r.bottom + 4, maxHeight: Math.min(600, below) };
  return { sheet: false, left, width, bottom: vh - r.top + 4, maxHeight: Math.min(600, above) };
}

/** Особый пункт над списком моделей: «Авто (выбирает Grok)», «Claude Code по умолчанию». */
export interface SpecialOption {
  value: string;
  label: string;
  sub?: string;
}

/** «Авто»: модель выбирает маршрутизатор (Grok) по описанию задачи или первому сообщению. */
export const AUTO_OPTION: SpecialOption = {
  value: 'auto',
  get label() {
    return t('chat.models.autoLabel');
  },
  get sub() {
    return t('chat.models.autoSub');
  },
};

/** «Claude Code по умолчанию»: без --model. */
export const DEFAULT_OPTION: SpecialOption = {
  value: 'default',
  get label() {
    return t('chat.models.defaultLabel');
  },
  get sub() {
    return t('chat.models.defaultSub');
  },
};

/** Выбор модели: «Из настроек», самые используемые в проекте и модели CLIProxy по провайдерам. */
export function ModelPicker({
  info,
  value,
  onChange,
  title,
  projectId,
  defaultLabel,
  defaultSub,
  special = [],
}: {
  info: ModelsInfo | null;
  value: string;
  onChange: (model: string) => void;
  title?: string;
  /** Проект чата или доски: для «Чаще всего в …». */
  projectId?: string;
  /** Подпись пункта '' (по умолчанию «Модель: <из настроек>»). */
  defaultLabel?: string;
  defaultSub?: string;
  /** Особые пункты сразу под пунктом ''. */
  special?: SpecialOption[];
}) {
  useLang();
  const models = useMemo(() => info?.models ?? [], [info]);
  const [open, setOpen] = useState(false);
  const [opens, setOpens] = useState(0);
  const [query, setQuery] = useState('');
  const [tab, setTab] = useState('all');
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [active, setActive] = useState(0);
  const [placement, setPlacement] = useState<Placement | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const uid = useId().replace(/:/g, '');
  const usage = useApi<ModelUsageInfo>(
    projectId ? `/api/models/usage?project=${encodeURIComponent(projectId)}` : null,
    opens,
  ).data;

  const byId = useMemo(() => new Map(models.map((m) => [m.id, m])), [models]);
  const current = value ? byId.get(value) : undefined;
  const fallback =
    defaultLabel ?? (info?.defaultModel ? t('chat.models.model', { model: shortModel(info.defaultModel, models) }) : t('chat.models.modelAuto'));
  const specialHit = special.find((o) => o.value === value);
  const triggerProvider = value && !specialHit ? (current?.provider ?? guessProvider(value)) : null;
  // Провайдер — в чипе, поэтому префикс «cursor/» в имени не повторяем.
  const triggerText = specialHit
    ? specialHit.label
    : value
      ? shortModel(value, models).replace(new RegExp(`^${triggerProvider}/`), '')
      : fallback;
  const hint = [title ?? t('chat.models.modelWord'), value || '', info?.error ? `CLIProxy: ${info.error}` : '']
    .filter(Boolean)
    .join('\n');

  const close = (focusTrigger: boolean) => {
    setOpen(false);
    if (focusTrigger) triggerRef.current?.focus();
  };

  const choose = (id: string) => {
    onChange(id);
    close(true);
  };

  const show = () => {
    if (!triggerRef.current) return;
    setPlacement(place(triggerRef.current));
    setQuery('');
    setTab('all');
    setExpanded(new Set());
    setOpens((n) => n + 1);
    setOpen(true);
  };

  // Позиция — при открытии и при смене размера окна или прокрутке страницы (не самого списка).
  useEffect(() => {
    if (!open) return;
    const update = (e?: Event) => {
      if (e?.target instanceof Node && popRef.current?.contains(e.target)) return;
      if (triggerRef.current) setPlacement(place(triggerRef.current));
    };
    const onDown = (e: PointerEvent) => {
      const t = e.target as Node;
      if (popRef.current?.contains(t) || triggerRef.current?.contains(t)) return;
      close(false);
    };
    window.addEventListener('resize', update);
    window.addEventListener('scroll', update, true);
    document.addEventListener('pointerdown', onDown, true);
    return () => {
      window.removeEventListener('resize', update);
      window.removeEventListener('scroll', update, true);
      document.removeEventListener('pointerdown', onDown, true);
    };
  }, [open]);

  const q = query.trim().toLowerCase();
  const groups = useMemo(() => groupModels(models), [models]);

  // Счётчики вкладок — с учётом поиска.
  const counts = useMemo(
    () => groups.map(([p, list]) => [p, list.filter((m) => matches(m, q)).length] as const),
    [groups, q],
  );
  const total = counts.reduce((s, [, n]) => s + n, 0);
  const inTab = (provider: string) => tab === 'all' || tab === provider;

  const items: Item[] = [];
  const sections: ReactNode[] = [];
  const option = (key: string, value_: string, body: () => ReactNode) => {
    const index = items.length;
    items.push({ value: value_ });
    return (active_: number) => {
      const id = `${uid}-o${index}`;
      return (
        <div
          key={key}
          id={id}
          role="option"
          aria-selected={value === value_}
          className={`mp-option${index === active_ ? ' active' : ''}${value === value_ ? ' selected' : ''}`}
          onMouseMove={() => index !== active && setActive(index)}
          onClick={() => choose(value_)}
        >
          {body()}
          {value === value_ && (
            <span className="mp-check">
              <Icon name="check" />
            </span>
          )}
        </div>
      );
    };
  };

  const modelBody = (m: ModelEntry, extra?: ReactNode) => () => (
    <span
      className="mp-text"
      title={optionTitle(m)}
    >
      <span className="mp-name">
        {m.label ?? m.id}
        {m.exhausted ? (
          <span className="chip tiny warn">{m.exhausted}</span>
        ) : (
          !m.available && <span className="chip tiny warn">{t('chat.models.accountUnavailable')}</span>
        )}
      </span>
      {(m.label && m.label !== m.id) || extra || otherOwner(m) ? (
        <span className="mp-sub">
          {m.label && m.label !== m.id && <span className="mp-id">{m.id}</span>}
          {otherOwner(m) && <span className="mp-id">{t('chat.models.proxyProvider', { owner: otherOwner(m) ?? '' })}</span>}
          {extra}
        </span>
      ) : null}
    </span>
  );

  // «Модель: авто» и сохранённая модель, которой уже нет в списке.
  const top: ((a: number) => ReactNode)[] = [];
  if (
    tab === 'all' &&
    (!q || t('chat.models.searchHay').includes(q) || fallback.toLowerCase().includes(q))
  ) {
    top.push(
      option('default', '', () => (
        <span className="mp-text">
          <span className="mp-name">{fallback}</span>
          <span className="mp-sub">{defaultSub ?? t('chat.models.projectDefault')}</span>
        </span>
      )),
    );
  }
  if (tab === 'all') {
    for (const o of special) {
      if (q && !`${o.label} ${o.sub ?? ''} ${o.value}`.toLowerCase().includes(q)) continue;
      top.push(
        option(`special-${o.value}`, o.value, () => (
          <span className="mp-text">
            <span className="mp-name">{o.label}</span>
            {o.sub && <span className="mp-sub">{o.sub}</span>}
          </span>
        )),
      );
    }
  }
  if (value && !current && !specialHit && (!q || value.toLowerCase().includes(q)) && inTab(guessProvider(value))) {
    top.push(
      option('unknown', value, () => (
        <span className="mp-text">
          <span className="mp-name">{value}</span>
          <span className="mp-sub">{t('chat.models.notListed')}</span>
        </span>
      )),
    );
  }
  if (top.length) sections.push(<div key="top">{top.map((r) => r(active))}</div>);

  // Чаще всего в проекте — по серверному счётчику ходов.
  const used = (usage?.models ?? []).filter((u) => {
    const m = byId.get(u.model);
    const meta = m ?? { id: u.model, label: null, provider: guessProvider(u.model) };
    return inTab(meta.provider) && matches(meta, q);
  });
  if (used.length) {
    const rows = used.map((u) => {
      const m = byId.get(u.model);
      const provider = m?.provider ?? guessProvider(u.model);
      const count = u.turns > 0 ? t('chat.models.turns', { n: u.turns }) : t('chat.models.longAgo');
      return option(`used-${u.model}`, u.model, () => (
        <span className="mp-text">
          <span className="mp-name">
            {m?.label ?? u.model}
            <ProviderChip provider={provider} />
          </span>
          <span className="mp-sub">
            {m?.label && m.label !== m.id && <span className="mp-id">{m.id}</span>}
            <span className="mp-count">{count}</span>
          </span>
        </span>
      ));
    });
    const heading =
      usage?.scope === 'all' ? t('chat.models.usedAll') : t('chat.models.usedIn', { project: usage?.projectName ?? t('chat.models.projectWord') });
    sections.push(
      <div
        key="used"
        role="group"
        aria-label={heading}
      >
        <div className="mp-group">{heading}</div>
        {rows.map((r) => r(active))}
      </div>,
    );
  }

  for (const [provider, list] of groups) {
    if (!inTab(provider)) continue;
    const rows: ((a: number) => ReactNode)[] = [];
    for (const row of collapse(list)) {
      const hits = [row.model, ...row.aliases].filter((m) => matches(m, q));
      if (!hits.length) continue;
      const open_ =
        expanded.has(row.model.id) ||
        (q && row.aliases.some((a) => matches(a, q))) ||
        row.aliases.some((a) => a.id === value);
      const more = row.aliases.length ? (
        <button
          type="button"
          className="mp-more"
          tabIndex={-1}
          aria-expanded={Boolean(open_)}
          title={row.aliases.map((a) => a.id).join('\n')}
          onClick={(e) => {
            e.stopPropagation();
            const next = new Set(expanded);
            if (next.has(row.model.id)) next.delete(row.model.id);
            else next.add(row.model.id);
            setExpanded(next);
            inputRef.current?.focus();
          }}
        >
          {open_
            ? t('chat.models.collapse')
            : t('chat.models.moreVariants', { n: row.aliases.length })}
        </button>
      ) : null;
      rows.push(option(row.model.id, row.model.id, modelBody(row.model, more)));
      if (open_) {
        for (const a of row.aliases) {
          rows.push(
            option(a.id, a.id, () => (
              <span
                className="mp-text mp-alias"
                title={optionTitle(a)}
              >
                <span className="mp-name mp-id">{a.id}</span>
                <span className="mp-sub">
                  {t('chat.models.variantId')}{a.source === 'alias' ? ` · ${t('chat.models.aliasShort')}` : ''}
                  {a.exhausted ? ` · ${a.exhausted}` : !a.available && ` · ${t('chat.models.accountUnavailable')}`}
                </span>
              </span>
            )),
          );
        }
      }
    }
    if (!rows.length) continue;
    sections.push(
      <div
        key={provider}
        role="group"
        aria-label={providerLabel(provider)}
      >
        <div className={`mp-group mp-p-${PROVIDERS[provider] ? provider : 'other'}`}>
          {providerLabel(provider)}
          <span className="mp-group-count">{list.filter((m) => matches(m, q)).length}</span>
        </div>
        {rows.map((r) => r(active))}
      </div>,
    );
  }

  const count = items.length;
  const activeIndex = Math.min(active, Math.max(0, count - 1));

  // При открытии — на выбранную модель; при смене поиска или вкладки — на первую.
  useLayoutEffect(() => {
    if (!open) return;
    const i = items.findIndex((it) => it.value === value);
    setActive(i < 0 ? 0 : i);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, usage]);

  useEffect(() => {
    if (!open) return;
    document.getElementById(`${uid}-o${activeIndex}`)?.scrollIntoView({ block: 'nearest' });
  }, [open, activeIndex, uid]);

  const onKeyDown = (e: ReactKeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
      return;
    }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!count) return;
      const step = e.key === 'ArrowDown' ? 1 : -1;
      setActive((activeIndex + step + count) % count);
      return;
    }
    if (e.key === 'PageDown' || e.key === 'PageUp') {
      e.preventDefault();
      if (count) setActive(Math.max(0, Math.min(count - 1, activeIndex + (e.key === 'PageDown' ? 8 : -8))));
      return;
    }
    if (e.key === 'Enter' && e.target === inputRef.current) {
      e.preventDefault();
      const it = items[activeIndex];
      if (it) choose(it.value);
      return;
    }
    // Печать — в поиск, где бы ни был фокус.
    if (e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey && e.target !== inputRef.current) {
      inputRef.current?.focus();
    }
  };

  const tabs: [string, string, number][] = [
    ['all', t('chat.models.all'), total],
    ...counts.map(([p, n]) => [p, providerLabel(p), n] as [string, string, number]),
  ];

  const pop =
    open && placement
      ? createPortal(
          <>
            {placement.sheet && (
              <div
                className="mp-backdrop"
                onClick={() => close(false)}
              />
            )}
            <div
              ref={popRef}
              className={`mp-pop${placement.sheet ? ' sheet' : ''}`}
              style={{
                left: placement.left,
                width: placement.width,
                top: placement.top,
                bottom: placement.bottom,
                maxHeight: placement.maxHeight,
              }}
              onKeyDown={onKeyDown}
            >
              <div className="mp-search">
                <Icon name="search" />
                <input
                  ref={inputRef}
                  autoFocus
                  value={query}
                  onChange={(e) => {
                    setQuery(e.target.value);
                    setActive(0);
                  }}
                  placeholder={t('chat.models.searchPlaceholder')}
                  role="combobox"
                  aria-expanded
                  aria-controls={`${uid}-list`}
                  aria-activedescendant={count ? `${uid}-o${activeIndex}` : undefined}
                  aria-autocomplete="list"
                  aria-label={t('chat.models.searchLabel')}
                  spellCheck={false}
                />
                {placement.sheet && (
                  <button
                    type="button"
                    className="icon-btn"
                    onClick={() => close(true)}
                    aria-label={t('common.close')}
                  >
                    <Icon name="x" />
                  </button>
                )}
              </div>
              {groups.length > 1 && (
                <div
                  className="mp-tabs"
                  role="tablist"
                  aria-label={t('chat.models.providers')}
                >
                  {tabs.map(([p, label, n]) => (
                    <button
                      key={p}
                      type="button"
                      role="tab"
                      aria-selected={tab === p}
                      className={`mp-tab mp-p-${p === 'all' || PROVIDERS[p] ? p : 'other'}${tab === p ? ' on' : ''}${n ? '' : ' empty'}`}
                      onClick={() => {
                        setTab(p);
                        setActive(0);
                        inputRef.current?.focus();
                      }}
                    >
                      {label}
                      <span className="mp-tab-count">{n}</span>
                    </button>
                  ))}
                </div>
              )}
              {info?.error && (
                <div className="mp-error">
                  <Icon name="alert" />
                  <span>{t('chat.models.unavailable', { error: info.error })}</span>
                </div>
              )}
              <div
                id={`${uid}-list`}
                className="mp-list"
                role="listbox"
                aria-label={t('chat.models.models')}
              >
                {!info && <div className="mp-empty">{t('chat.models.loading')}</div>}
                {sections}
                {info && !count && <div className="mp-empty">{q ? t('chat.models.nothingFoundFor', { query: query.trim() }) : t('chat.models.nothingFound')}</div>}
              </div>
              {!placement.sheet && (
                <div className="mp-foot">
                  <kbd>↑</kbd>
                  <kbd>↓</kbd> {t('chat.models.keySelect')} · <kbd>Enter</kbd> {t('chat.models.keyTake')} · <kbd>Esc</kbd> {t('chat.models.keyClose')}
                </div>
              )}
            </div>
          </>,
          // Внутри модального <dialog> список должен быть в том же верхнем слое, иначе он под диалогом.
          triggerRef.current?.closest('dialog') ?? document.body,
        )
      : null;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`mp-trigger${open ? ' open' : ''}`}
        title={hint}
        aria-label={t('chat.models.model', { model: triggerText })}
        aria-haspopup="listbox"
        aria-expanded={open}
        onClick={() => (open ? close(false) : show())}
        onKeyDown={(e) => {
          if (!open && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
            e.preventDefault();
            show();
          }
        }}
      >
        <span className="mp-trigger-name">{triggerText}</span>
        {triggerProvider && <ProviderChip provider={triggerProvider} />}
        {info?.error && <span className="mp-trigger-warn" />}
        <svg
          className="mp-chevron"
          viewBox="0 0 24 24"
          aria-hidden
        >
          <path d="m6 9 6 6 6-6" />
        </svg>
      </button>
      {pop}
    </>
  );
}

export function ProviderChip({ provider }: { provider: string }) {
  return <span className={`mp-chip mp-p-${PROVIDERS[provider] ? provider : 'other'}`}>{providerLabel(provider)}</span>;
}
