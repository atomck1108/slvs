import { useEffect, useState } from 'react';
import { api, useApi } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { useAction, Msg } from './ui.tsx';

// ---------- конфиг ----------

interface Fields {
  host: string | null;
  port: number | null;
  authDir: string | null;
  debug: boolean | null;
  loggingToFile: boolean | null;
  requestLog: boolean | null;
  requestRetry: number | null;
  maxRetryInterval: number | null;
  proxyUrl: string | null;
  routingStrategy: string | null;
  allowRemote: boolean | null;
}
interface ConfigInfo {
  path: string | null;
  exists: boolean;
  layout?: string;
  fields?: Fields;
  strategies?: string[];
  backups?: number;
}

export function ConfigCard({ tick, onChanged }: { tick: number; onChanged: () => void }) {
  const info = useApi<ConfigInfo>('/api/cliproxy/config', tick);
  const [f, setF] = useState<Fields | null>(null);
  useEffect(() => {
    if (info.data?.fields) setF(info.data.fields);
  }, [info.data]);
  const { busy, msg, run } = useAction(onChanged);
  const c = info.data;
  if (!c) return null;
  if (!c.exists || !f || !c.fields) {
    return (
      <section className="card">
        <div className="card-title">{t('integrations.config.title')}</div>
        <p className="muted small">{t('integrations.config.noFile', { path: c.path ? ` (${c.path})` : '' })}</p>
      </section>
    );
  }
  const orig = c.fields;
  const changed = Object.fromEntries(Object.entries(f).filter(([k, v]) => v !== orig[k as keyof Fields]));
  const dirty = Object.keys(changed).length > 0;
  const set = <K extends keyof Fields>(k: K, v: Fields[K]) => setF({ ...f, [k]: v });
  const num = (v: string) => (v.trim() === '' ? null : Number(v));
  const save = (restart: boolean) =>
    run(restart ? 'restart' : 'save', async () => (await api<{ message: string }>('/api/cliproxy/admin/config', { json: { fields: changed, restart } })).message);
  return (
    <section className="card">
      <div className="card-title">{t('integrations.config.title')}</div>
      <p className="muted small">
        {c.path} · {c.layout === 'v8' ? t('integrations.config.layoutV8') : t('integrations.config.layoutOld')}.{' '}
        {t('integrations.config.note', { backups: c.backups ? t('integrations.config.backupsNow', { n: c.backups }) : '' })}
      </p>
      <fieldset
        className="settings-grid"
      >
        <label className="field">
          <span>{t('integrations.config.host')}</span>
          <input
            value={f.host ?? ''}
            placeholder={t('integrations.config.hostPlaceholder')}
            onChange={(e) => set('host', e.target.value)}
          />
        </label>
        <label className="field">
          <span>{t('integrations.config.port')}</span>
          <input
            inputMode="numeric"
            value={f.port ?? ''}
            onChange={(e) => set('port', num(e.target.value))}
          />
        </label>
        <label className="field">
          <span>{t('integrations.config.authDir')}</span>
          <input
            value={f.authDir ?? ''}
            onChange={(e) => set('authDir', e.target.value)}
          />
        </label>
        <label className="field">
          <span>{t('integrations.config.proxyUrl')}</span>
          <input
            value={f.proxyUrl ?? ''}
            placeholder={t('integrations.config.proxyPlaceholder')}
            onChange={(e) => set('proxyUrl', e.target.value)}
          />
        </label>
        <label className="field">
          <span>{t('integrations.config.strategy')}</span>
          <select
            value={f.routingStrategy ?? 'round-robin'}
            onChange={(e) => set('routingStrategy', e.target.value)}
          >
            {(c.strategies ?? []).map((x) => (
              <option key={x}>{x}</option>
            ))}
          </select>
        </label>
        <label className="field">
          <span>{t('integrations.config.retry')}</span>
          <input
            inputMode="numeric"
            value={f.requestRetry ?? ''}
            onChange={(e) => set('requestRetry', num(e.target.value))}
          />
        </label>
        <label className="field">
          <span>{t('integrations.config.retryInterval')}</span>
          <input
            inputMode="numeric"
            value={f.maxRetryInterval ?? ''}
            onChange={(e) => set('maxRetryInterval', num(e.target.value))}
          />
        </label>
        <div className="cpx-toggles">
          {(
            [
              ['loggingToFile', t('integrations.config.logToFile')],
              ['requestLog', t('integrations.config.requestLog')],
              ['debug', t('integrations.config.debug')],
              ['allowRemote', t('integrations.config.allowRemote')],
            ] as const
          ).map(([k, label]) => (
            <label
              key={k}
              className="settings-toggle"
            >
              <input
                type="checkbox"
                checked={f[k] === true}
                onChange={(e) => set(k, e.target.checked)}
              />
              <span>{label}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <div className="cpx-actions">
        <button
          type="button"
          className="btn primary"
          disabled={!dirty || busy !== null}
          onClick={() => void save(true)}
        >
          {t('integrations.config.saveRestart')}
        </button>
        <button
          type="button"
          className="btn"
          disabled={!dirty || busy !== null}
          onClick={() => void save(false)}
        >
          {t('integrations.config.saveOnly')}
        </button>
        {dirty && (
          <button
            type="button"
            className="btn"
            onClick={() => setF(orig)}
          >
            {t('common.cancel')}
          </button>
        )}
      </div>
      <Msg msg={msg} />
    </section>
  );
}
