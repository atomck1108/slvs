import { useState } from 'react';
import type { FailoverChain, FailoverEvent, FailoverRole, FailoverView, ModelEntry, ProjectInfo } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { refreshesModels } from '../modelsEvents.ts';
import { useBothub } from '../desk.ts';
import { dateTime, relativeTime } from '../format.ts';
import { CardFold } from './CardFold.tsx';
import { Icon } from './Icon.tsx';
import { ModelPicker, shortModel, useModels } from './ModelPicker.tsx';
import {
  GROUP_SHOWN,
  GROUPS,
  type ProviderGroup,
  groupByProvider,
  groupLabel,
  isBothubEntry,
  moveItem,
  paidTrap,
  providerTotals,
  skipReasons,
  visibleChain,
} from '../failoverChain.ts';

const ROLE_LABEL: Record<FailoverRole, string> = {
  default: 'Чаты',
  curator: 'Куратор доски',
  task: 'Агенты задач',
};

function useFailover(project: string) {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'model-failover' || refreshesModels(e) || e.type === 'claude-stop') setTick((t) => t + 1);
  });
  return useApi<FailoverView>(`/api/models/fallback${project ? `?project=${encodeURIComponent(project)}` : ''}`, tick);
}

/** Настройки «Переключение моделей»: цепочки по ролям, перетаскиваются мышью или стрелками. */
export function FailoverSettings({ projects }: { projects: Pick<ProjectInfo, 'id' | 'name'>[] }) {
  const [project, setProject] = useState('');
  const view = useFailover(project);
  const bothub = useBothub();
  const models = useModels(project || projects[0]?.id || '');
  const [error, setError] = useState<string | null>(null);

  const save = async (role: FailoverRole, chain: string[] | null) => {
    setError(null);
    try {
      await api('/api/models/fallback', { json: { project: project || null, role, chain } });
      await view.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const setPaid = async (on: boolean) => {
    setError(null);
    try {
      await api('/api/models/fallback/paid', { json: { allowPaid: on } });
      await view.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };

  const v = view.data;
  const trap = v && bothub ? paidTrap(v) : [];
  return (
    <section
      className="card failover-card"
      id="failover"
    >
      <h2 className="card-title">
        <Icon name="settings" />
        Переключение моделей
        {v && !v.enabled && <span className="chip tiny warn">выключено (models.fallback.enabled)</span>}
      </h2>
      <p className="muted small">
        Модель недоступна — лимит подписки Claude (95 %), кончились деньги или квота провайдера, модель не поддерживается, 5xx подряд — панель сама берёт следующую доступную модель
        роли и повторяет сорванное сообщение. Исчерпанные провайдеры пропускаются.
        {bothub
          ? ' BotHub (оплата по факту), поставленный в цепочку здесь или в конфиге, берётся всегда — это и есть согласие; во встроенной цепочке, в «Авто» и для доски — только с переключателем ниже.'
          : ''}{' '}
        {v?.returnToPreferred !== false ? 'Когда своя модель снова доступна, сессия возвращается на неё между ходами.' : ''} Не больше {v?.maxSwitchesPerHour ?? 4} переключений
        сессии за час.
      </p>
      {v && bothub && (
        <label
          className="check small"
          title="router.allowPaid в DATA_DIR/desk.config.json — действует сразу, без перезапуска панели"
        >
          <input
            type="checkbox"
            checked={v.allowPaid}
            onChange={(e) => void setPaid(e.target.checked)}
          />
          Оплата по факту (BotHub): «Авто», доска и встроенная цепочка тоже могут брать BotHub
        </label>
      )}
      {trap.length > 0 && (
        <div className="banner warn">
          BotHub в цепочке, но оплата по факту запрещена: в цепочке {trap.map((r) => `«${ROLE_LABEL[r as FailoverRole]}»`).join(', ')} (встроенной) модели BotHub сейчас
          пропускаются. Включите «Оплата по факту (BotHub)» или задайте цепочку здесь — своя цепочка с BotHub работает без флага.
        </div>
      )}
      <label className="failover-project small">
        Цепочки для{' '}
        <select
          value={project}
          onChange={(e) => setProject(e.target.value)}
        >
          <option value="">всех проектов</option>
          {projects.map((p) => (
            <option
              key={p.id}
              value={p.id}
            >
              проекта «{p.name}»
            </option>
          ))}
        </select>
      </label>
      {error && <div className="banner error">{error}</div>}
      {view.error && <div className="banner error">{view.error}</div>}
      <div className="failover-roles">
        {v?.chains.map((c) => (
          <RoleChain
            key={`${project}:${c.role}`}
            chain={c}
            models={models.data}
            bothub={bothub}
            projectId={project || undefined}
            onSave={(next) => void save(c.role, next)}
          />
        ))}
      </div>
    </section>
  );
}

function RoleChain({
  chain,
  models,
  bothub,
  projectId,
  onSave,
}: {
  chain: FailoverChain;
  models: ReturnType<typeof useModels>['data'];
  /** BotHub настроен: без него `bothub/*` встроенной цепочки и группа BotHub не показываются. */
  bothub: boolean;
  projectId?: string;
  onSave: (chain: string[] | null) => void;
}) {
  const [dragFrom, setDragFrom] = useState<number | null>(null);
  const [over, setOver] = useState<number | null>(null);
  const list = visibleChain(chain.chain, bothub);
  const label = (id: string) => groupLabel(id) ?? shortModel(id, models?.models);
  const sourceText = chain.source === 'saved' ? 'задана здесь' : chain.source === 'config' ? 'из desk.config.json' : 'по умолчанию';
  return (
    <div className="failover-role">
      <div className="failover-role-head">
        <strong>{ROLE_LABEL[chain.role]}</strong>
        <span className="chip tiny muted">{sourceText}</span>
        {chain.source === 'saved' && (
          <button
            className="link-btn small"
            onClick={() => onSave(null)}
            title="Сбросить на цепочку из конфига или встроенную"
          >
            сбросить
          </button>
        )}
      </div>
      <ol className="failover-list">
        <li className="failover-item preferred muted small">своя модель сессии</li>
        {list.map((id, i) => (
          <li
            key={id}
            className={`failover-item${over === i && dragFrom !== null && dragFrom !== i ? ' drop-target' : ''}${dragFrom === i ? ' dragging' : ''}`}
            draggable
            onDragStart={(e) => {
              setDragFrom(i);
              e.dataTransfer.effectAllowed = 'move';
              e.dataTransfer.setData('text/plain', id);
            }}
            onDragOver={(e) => {
              e.preventDefault();
              setOver(i);
            }}
            onDragLeave={() => setOver((o) => (o === i ? null : o))}
            onDrop={(e) => {
              e.preventDefault();
              if (dragFrom !== null) onSave(moveItem(list, dragFrom, i));
              setDragFrom(null);
              setOver(null);
            }}
            onDragEnd={() => {
              setDragFrom(null);
              setOver(null);
            }}
          >
            <span
              className="failover-grip"
              aria-hidden
            >
              ⋮⋮
            </span>
            <span className="failover-n">{i + 1}.</span>
            <span
              className="failover-name"
              title={id}
            >
              {label(id)}
            </span>
            <span className="failover-actions">
              <button
                className="icon-btn tiny"
                disabled={i === 0}
                onClick={() => onSave(moveItem(list, i, i - 1))}
                title="Выше"
                aria-label="Выше"
              >
                ↑
              </button>
              <button
                className="icon-btn tiny"
                disabled={i === list.length - 1}
                onClick={() => onSave(moveItem(list, i, i + 1))}
                title="Ниже"
                aria-label="Ниже"
              >
                ↓
              </button>
              <button
                className="icon-btn tiny"
                onClick={() => onSave(list.filter((x) => x !== id))}
                title="Убрать"
                aria-label="Убрать"
              >
                ×
              </button>
            </span>
          </li>
        ))}
      </ol>
      <div className="failover-add">
        <ModelPicker
          info={models}
          value=""
          projectId={projectId}
          defaultLabel="+ модель или группа"
          title="Добавить в цепочку"
          special={GROUPS.filter((g) => !list.includes(g.value) && (bothub || !isBothubEntry(g.value)))}
          onChange={(id) => {
            if (id && !list.includes(id)) onSave([...list, id]);
          }}
        />
      </div>
      {chain.expanded.length > 0 && (
        <ExpandedChain
          expanded={chain.expanded}
          models={models?.models}
        />
      )}
    </div>
  );
}

/** Раскрытая цепочка «Сейчас»: свёрнута, если длинная; внутри — по провайдерам, не больше десятка на виду. */
function ExpandedChain({ expanded, models }: { expanded: FailoverChain['expanded']; models: ModelEntry[] | undefined }) {
  const groups = groupByProvider(expanded);
  const totals = providerTotals(models);
  const available = expanded.filter((m) => !m.reason).length;
  const first = expanded.find((m) => !m.reason);
  const skipped = skipReasons(expanded);
  const long = expanded.length > GROUP_SHOWN || groups.length > 2;
  return (
    <>
      <details
        className="failover-now small"
        open={!long}
      >
        <summary>
          Сейчас: {expanded.length} {plural(expanded.length, 'модель', 'модели', 'моделей')}, доступно {available}
          {first && <span className="muted"> · первая — {shortModel(first.id, models)}</span>}
        </summary>
        {groups.map((g, gi) => (
          <ProviderRun
            key={`${gi}:${g.key}`}
            group={g}
            total={totals[g.key]}
            models={models}
          />
        ))}
      </details>
      {skipped.length > 0 && (
        <ul className="failover-skipped small muted">
          {skipped.map((r) => (
            <li key={r.reason}>
              пропущены ({r.ids.length}): {r.reason} — {r.ids.slice(0, 3).map((id) => shortModel(id, models)).join(', ')}
              {r.ids.length > 3 ? ` и ещё ${r.ids.length - 3}` : ''}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

function ProviderRun({ group, total, models }: { group: ProviderGroup<FailoverChain['expanded'][number]>; total?: number; models: ModelEntry[] | undefined }) {
  const [all, setAll] = useState(false);
  const count = group.shown.length + group.hidden.length;
  const items = all ? [...group.shown, ...group.hidden] : group.shown;
  // «10 из 214»: на виду десяток, остальные — под «показать все» (или их отрезал сервер, GROUP_LIMIT).
  const of = group.hidden.length > 0 ? `${group.shown.length} из ${count}` : total && total > count ? `${count} из ${total}` : String(count);
  const body = (
    <span className="failover-run-models">
      {items.map((m, i) => (
        <span key={m.id}>
          {i > 0 && ' → '}
          <span
            className={m.reason ? 'failover-off' : 'failover-on'}
            title={m.reason ? `${m.id}: ${m.reason}` : `${m.id}: доступна`}
          >
            {shortModel(m.id, models)}
          </span>
        </span>
      ))}
      {group.hidden.length > 0 && (
        <button
          className="link-btn small"
          onClick={() => setAll((a) => !a)}
        >
          {all ? 'свернуть' : `показать все (${count})`}
        </button>
      )}
    </span>
  );
  // Одна-две модели провайдера — сразу строкой, без лишнего раскрытия.
  if (count <= 2)
    return (
      <div className="failover-run">
        <span className="failover-run-name">{group.label}:</span> {body}
      </div>
    );
  return (
    <details className="failover-run">
      <summary>
        <span className="failover-run-name">{group.label}</span> · {of}, доступно {group.available}
      </summary>
      {body}
    </details>
  );
}

function plural(n: number, one: string, few: string, many: string): string {
  const d = n % 10;
  const h = n % 100;
  if (d === 1 && h !== 11) return one;
  if (d >= 2 && d <= 4 && (h < 12 || h > 14)) return few;
  return many;
}

const KIND_TEXT: Record<FailoverEvent['kind'], string> = {
  switch: 'переключено',
  return: 'вернулась',
  none: 'не на что',
  capped: 'много за час',
};

/** Список «Переключения» на странице «Лимиты». */
export function FailoverLog() {
  const view = useFailover('');
  const events = view.data?.events ?? [];
  const switched = view.data?.switched ?? [];
  return (
    <CardFold
      className="failover-log"
      title={
        <>
          <Icon name="history" />
          Переключения
          {switched.length > 0 && <span className="chip tiny warn">на запасной: {switched.length}</span>}
        </>
      }
      hint={events.length > 0 ? `событий: ${events.length}` : undefined}
    >
      <p className="muted small">
        Цепочки запасных моделей настраиваются в{' '}
        <a href="#/p/_failover/settings">Настройки → Переключение моделей</a>.
      </p>
      {events.length === 0 ? (
        <div className="empty-small">Переключений ещё не было.</div>
      ) : (
        <ul className="failover-events">
          {events.map((e) => (
            <li
              key={`${e.at}:${e.sessionId}:${e.kind}`}
              className={`failover-event kind-${e.kind}`}
            >
              <span
                className="muted small"
                title={dateTime(e.at)}
              >
                {relativeTime(e.at)}
              </span>
              <span
                className="failover-title"
                title={e.title}
              >
                {e.taskId ? `Задача · ${e.title.replace(/^Задача · /, '')}` : e.title}
              </span>
              <span className="failover-move">
                <code>{e.from ?? 'по умолчанию'}</code> → <code>{e.to ?? (e.kind === 'switch' || e.kind === 'return' ? 'по умолчанию' : '—')}</code>
                {e.restarted && <span className="chip tiny muted">перезапуск</span>}
              </span>
              <span className={`chip tiny ${e.kind === 'switch' || e.kind === 'return' ? 'ok' : 'warn'}`}>{KIND_TEXT[e.kind]}</span>
              <span className="failover-reason small muted">{e.reason}</span>
            </li>
          ))}
        </ul>
      )}
    </CardFold>
  );
}
