import { useState } from 'react';
import type { FailoverChain, FailoverEvent, FailoverRole, FailoverView, ModelEntry, ProjectInfo } from '../../../shared/types.ts';
import { api, errorText, useApi, useDeskEvents } from '../api.ts';
import { refreshesModels } from '../modelsEvents.ts';
import { useBothub } from '../desk.ts';
import { dateTime, relativeTime } from '../format.ts';
import { t, tMap, useLang } from '../i18n/index.ts';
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

const ROLE_LABEL = tMap<FailoverRole>({
  default: 'settings.fo.role.default',
  curator: 'settings.fo.role.curator',
  task: 'settings.fo.role.task',
});

function useFailover(project: string) {
  const [tick, setTick] = useState(0);
  useDeskEvents((e) => {
    if (e.type === 'model-failover' || refreshesModels(e) || e.type === 'claude-stop') setTick((n) => n + 1);
  });
  return useApi<FailoverView>(`/api/models/fallback${project ? `?project=${encodeURIComponent(project)}` : ''}`, tick);
}

/** Настройки «Переключение моделей»: цепочки по ролям, перетаскиваются мышью или стрелками. */
export function FailoverSettings({ projects }: { projects: Pick<ProjectInfo, 'id' | 'name'>[] }) {
  useLang();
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
        {t('settings.fo.title')}
        {v && !v.enabled && <span className="chip tiny warn">{t('settings.fo.disabled')}</span>}
      </h2>
      <p className="muted small">
        {t('settings.fo.hint')}
        {bothub ? ` ${t('settings.fo.hintBothub')}` : ''}{' '}
        {v?.returnToPreferred !== false ? t('settings.fo.hintReturn') : ''} {t('settings.fo.hintMax', { n: v?.maxSwitchesPerHour ?? 4 })}
      </p>
      {v && bothub && (
        <label
          className="check small"
          title={t('settings.fo.paidTitle')}
        >
          <input
            type="checkbox"
            checked={v.allowPaid}
            onChange={(e) => void setPaid(e.target.checked)}
          />
          {t('settings.fo.paid')}
        </label>
      )}
      {trap.length > 0 && (
        <div className="banner warn">
          {t('settings.fo.trap', { roles: trap.map((r) => `«${ROLE_LABEL[r as FailoverRole]}»`).join(', ') })}
        </div>
      )}
      <label className="failover-project small">
        {t('settings.fo.chainsFor')}{' '}
        <select
          value={project}
          onChange={(e) => setProject(e.target.value)}
        >
          <option value="">{t('settings.fo.allProjects')}</option>
          {projects.map((p) => (
            <option
              key={p.id}
              value={p.id}
            >
              {t('settings.fo.ofProject', { name: p.name })}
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
  const sourceText = chain.source === 'saved' ? t('settings.fo.srcSaved') : chain.source === 'config' ? t('settings.fo.srcConfig') : t('settings.fo.srcDefault');
  return (
    <div className="failover-role">
      <div className="failover-role-head">
        <strong>{ROLE_LABEL[chain.role]}</strong>
        <span className="chip tiny muted">{sourceText}</span>
        {chain.source === 'saved' && (
          <button
            className="link-btn small"
            onClick={() => onSave(null)}
            title={t('settings.fo.resetTitle')}
          >
            {t('settings.fo.reset')}
          </button>
        )}
      </div>
      <ol className="failover-list">
        <li className="failover-item preferred muted small">{t('settings.fo.own')}</li>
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
                title={t('settings.fo.up')}
                aria-label={t('settings.fo.up')}
              >
                ↑
              </button>
              <button
                className="icon-btn tiny"
                disabled={i === list.length - 1}
                onClick={() => onSave(moveItem(list, i, i + 1))}
                title={t('settings.fo.down')}
                aria-label={t('settings.fo.down')}
              >
                ↓
              </button>
              <button
                className="icon-btn tiny"
                onClick={() => onSave(list.filter((x) => x !== id))}
                title={t('settings.fo.remove')}
                aria-label={t('settings.fo.remove')}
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
          defaultLabel={t('settings.fo.addLabel')}
          title={t('settings.fo.addTitle')}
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
          {t('settings.fo.now', { n: expanded.length, available })}
          {first && <span className="muted"> · {t('settings.fo.first', { model: shortModel(first.id, models) })}</span>}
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
              {t('settings.fo.skipped', { count: r.ids.length })}: {r.reason} — {r.ids.slice(0, 3).map((id) => shortModel(id, models)).join(', ')}
              {r.ids.length > 3 ? ` ${t('settings.fo.andMore', { n: r.ids.length - 3 })}` : ''}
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
  const of = group.hidden.length > 0 ? t('settings.fo.xOfY', { x: group.shown.length, y: count }) : total && total > count ? t('settings.fo.xOfY', { x: count, y: total }) : String(count);
  const body = (
    <span className="failover-run-models">
      {items.map((m, i) => (
        <span key={m.id}>
          {i > 0 && ' → '}
          <span
            className={m.reason ? 'failover-off' : 'failover-on'}
            title={m.reason ? `${m.id}: ${m.reason}` : `${m.id}: ${t('settings.fo.available')}`}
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
          {all ? t('settings.fo.collapse') : t('settings.fo.showAll', { count })}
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
        <span className="failover-run-name">{group.label}</span> · {of}, {t('settings.fo.availableN', { n: group.available })}
      </summary>
      {body}
    </details>
  );
}

const KIND_TEXT = tMap<FailoverEvent['kind']>({
  switch: 'settings.fo.kind.switch',
  return: 'settings.fo.kind.return',
  none: 'settings.fo.kind.none',
  capped: 'settings.fo.kind.capped',
});

/** Список «Переключения» на странице «Лимиты». */
export function FailoverLog() {
  useLang();
  const view = useFailover('');
  const events = view.data?.events ?? [];
  const switched = view.data?.switched ?? [];
  return (
    <CardFold
      className="failover-log"
      title={
        <>
          <Icon name="history" />
          {t('settings.fo.log')}
          {switched.length > 0 && <span className="chip tiny warn">{t('settings.fo.onFallback', { n: switched.length })}</span>}
        </>
      }
      hint={events.length > 0 ? t('settings.fo.events', { n: events.length }) : undefined}
    >
      <p className="muted small">
        {t('settings.fo.logHint')}{' '}
        <a href="#/p/_failover/settings">{t('settings.fo.logLink')}</a>.
      </p>
      {events.length === 0 ? (
        <div className="empty-small">{t('settings.fo.noEvents')}</div>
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
                {e.taskId ? `${t('settings.fo.taskPrefix')} · ${e.title.replace(/^Задача · /, '')}` : e.title /* i18n-ok: server title prefix */}
              </span>
              <span className="failover-move">
                <code>{e.from ?? t('settings.fo.byDefault')}</code> → <code>{e.to ?? (e.kind === 'switch' || e.kind === 'return' ? t('settings.fo.byDefault') : '—')}</code>
                {e.restarted && <span className="chip tiny muted">{t('settings.fo.restarted')}</span>}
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
