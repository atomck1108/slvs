import { useState } from 'react';
import { api } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import type { KeyState, Status } from './types.ts';
import { Chip, Row, useAction, Msg } from './ui.tsx';

export function StatusCard({ s, onChanged }: { s: Status; onChanged: () => void }) {
  const { busy, msg, run } = useAction(onChanged);
  const managed = s.units.find((u) => u.managed) ?? null;
  const foreign = s.units.filter((u) => !u.managed);
  const service = async (action: string, unit?: string) => (await api<{ message: string }>('/api/cliproxy/admin/service', { json: { action, unit } })).message;
  const install = async () => {
    const r = await api<{ version: string; path: string; checksum: string; restarted: boolean; createdConfig: string | null; notes: string[] }>('/api/cliproxy/admin/install', { method: 'POST' });
    return [t('integrations.status.installed', { version: r.version, path: r.path }), r.checksum, r.restarted ? t('integrations.status.restarted') : '', r.createdConfig ? t('integrations.status.configCreated', { path: r.createdConfig }) : '', ...r.notes].filter(Boolean).join(' · ');
  };
  const ver = s.version ?? (s.installed ? t('integrations.status.versionUnknown') : '—');
  return (
    <section className="card">
      <div className="card-title cpx-title">
        <span>CLIProxy</span>
        {!s.installed ? <Chip tone="off">{t('integrations.status.notInstalled')}</Chip> : s.reachable ? <Chip tone="ok">{t('integrations.status.running')}</Chip> : <Chip tone="warn">{t('integrations.status.notRunning')}</Chip>}
      </div>
      <p className="muted small">
        {t('integrations.status.intro')}{' '}
        <a
          href={s.upstream}
          target="_blank"
          rel="noreferrer"
        >
          router-for-me/CLIProxyAPI
        </a>{' '}
        (MIT).
      </p>
      <div className="cpx-rows">
        <Row label={t('integrations.status.program')}>{s.binary ?? <span className="muted">{t('integrations.status.notFound', { dir: s.installDir })}</span>}</Row>
        <Row label={t('integrations.status.version')}>
          {ver}
          {s.latest && (
            <span className="muted">
              {' '}
              {t('integrations.status.latest', { version: s.latest.version })}
              {s.updateAvailable && <Chip tone="warn">{t('integrations.status.updateAvailable')}</Chip>}
            </span>
          )}
          {s.latestError && <span className="muted"> · {s.latestError}</span>}
        </Row>
        <Row label={t('integrations.status.config')}>
          {s.config ? (
            <>
              {s.config}
              {!s.configExists && <span className="muted"> {t('integrations.status.noFile')}</span>}
              {s.configLayout && <span className="muted"> · {s.configLayout === 'v8' ? t('integrations.config.layoutV8') : t('integrations.config.layoutOld')}</span>}
            </>
          ) : (
            <span className="muted">{t('integrations.status.configNotFound')}</span>
          )}
          {s.configError && <div className="cpx-err">{s.configError}</div>}
        </Row>
        <Row label={t('integrations.status.authDir')}>{s.authDir ?? <span className="muted">—</span>}</Row>
        <Row label={t('integrations.status.address')}>
          {s.baseUrl} {s.reachable ? <Chip tone="ok">{t('integrations.status.portOpen')}</Chip> : <Chip tone={s.installed ? 'warn' : 'off'}>{t('integrations.status.noReply')}</Chip>}
        </Row>
        <Row label={t('integrations.status.process')}>{s.process ? `pid ${s.process.pid}${s.process.supervised ? t('integrations.status.startedByPanel') : ''}` : <span className="muted">{t('common.none')}</span>}</Row>
        <Row label={t('integrations.status.service')}>
          {managed ? (
            <>
              {managed.name} · {managed.active ?? '?'} · {t('integrations.status.autostart', { state: managed.enabled === 'enabled' ? t('integrations.status.on') : t('integrations.status.off') })}
              {!managed.ours && <span className="muted">{t('integrations.status.yourUnit')}</span>}
            </>
          ) : s.launchd ? (
            <span className="muted">{t('integrations.status.launchd')}</span>
          ) : !s.systemd ? (
            <span className="muted">{t('integrations.status.noSystemd')}</span>
          ) : (
            <span className="muted">{t('integrations.status.notConfigured')}</span>
          )}
          {foreign.map((u) => (
            <div
              key={u.name}
              className="cpx-sub"
            >
              {t('integrations.status.foundUnit')} <b>{u.name}</b>
              {u.active && ` (${u.active}, ${u.enabled ?? '?'})`}
              {u.path ? ` — ${u.path}` : ''}
              {s.systemd && (
                <button
                  type="button"
                  className="btn small"
                  disabled={busy !== null}
                  onClick={() => void run('adopt', () => service('adopt', u.name))}
                >
                  {t('integrations.status.adopt')}
                </button>
              )}
            </div>
          ))}
        </Row>
      </div>
      <div className="cpx-actions">
        {(!s.installed || s.updateAvailable) && (
          <button
            type="button"
            className="btn primary"
            disabled={busy !== null || !s.latest}
            onClick={() => void run('install', install)}
          >
            {busy === 'install' ? t('integrations.status.downloading') : s.installed ? t('integrations.status.updateTo', { version: s.latest?.version ?? '' }) : t('integrations.status.install')}
          </button>
        )}
        {s.installed && !s.reachable && (
          <button
            type="button"
            className="btn"
            disabled={busy !== null}
            onClick={() => void run('start', () => service('start'))}
          >
            {t('integrations.status.start')}
          </button>
        )}
        {s.installed && s.running && (
          <>
            <button
              type="button"
              className="btn"
              disabled={busy !== null}
              onClick={() => void run('restart', () => service('restart'))}
            >
              {t('integrations.status.restart')}
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy !== null}
              onClick={() => {
                if (confirm(t('integrations.status.confirmStop'))) void run('stop', () => service('stop'));
              }}
            >
              {t('integrations.status.stop')}
            </button>
          </>
        )}
        {s.installed && (s.systemd || s.launchd) && (!managed || managed.enabled !== 'enabled') && foreign.length === 0 && (
          <button
            type="button"
            className="btn"
            disabled={busy !== null}
            onClick={() => void run('enable', () => service('enable'))}
          >
            {t('integrations.status.enableAutostart')}
          </button>
        )}
        {managed?.enabled === 'enabled' && (
          <button
            type="button"
            className="btn"
            disabled={busy !== null}
            onClick={() => void run('disable', () => service('disable'))}
          >
            {t('integrations.status.disableAutostart')}
          </button>
        )}
        <button
          type="button"
          className="btn"
          disabled={busy !== null}
          onClick={() => void run('check', async () => void (await api('/api/cliproxy/status?fresh=1')))}
        >
          {t('integrations.status.checkUpdates')}
        </button>
      </div>
      <Msg msg={msg} />
    </section>
  );
}

// ---------- ключи ----------

export function KeysCard({ s, onChanged }: { s: Status; onChanged: () => void }) {
  const { busy, msg, run } = useAction(onChanged);
  const [values, setValues] = useState<Record<string, string>>({});
  const setKey = (which: string, generate: boolean) =>
    run(which, async () => {
      const r = await api<{ message: string }>('/api/cliproxy/admin/keys', { json: generate ? { which, generate: true } : { which, value: values[which] ?? '' } });
      setValues((v) => ({ ...v, [which]: '' }));
      return r.message;
    });
  const rows: [string, string, KeyState, string][] = [
    ['client', t('integrations.keys.client'), s.clientKey, t('integrations.keys.clientHint')],
    ['management', t('integrations.keys.management'), s.managementKey, t('integrations.keys.managementHint')],
  ];
  return (
    <section className="card">
      <div className="card-title">{t('integrations.keys.title')}</div>
      <p className="muted small">
        {t('integrations.keys.stored', { file: s.keysFile })}
      </p>
      {rows.map(([which, label, k, hint]) => {
        const set = k.inFile || k.inEnv;
        const missing = which === 'client' && s.clientKeyInConfig === false;
        return (
          <div
            key={which}
            className="cpx-key"
          >
            <div className="cpx-key-head">
              <b>{label}</b> {set ? <Chip tone={missing ? 'fail' : 'ok'}>{missing ? t('integrations.keys.setNotInConfig') : t('integrations.keys.set')}</Chip> : <Chip tone="off">{t('integrations.keys.notSet')}</Chip>}
              {k.inEnv && <span className="muted small">{t('integrations.keys.fromEnv')}</span>}
              <div className="muted small">{hint}</div>
            </div>
            <div className="cpx-key-edit">
              <input
                type="password"
                autoComplete="new-password"
                placeholder={t('integrations.keys.newKey')}
                value={values[which] ?? ''}
                onChange={(e) => setValues({ ...values, [which]: e.target.value })}
              />
              <button
                type="button"
                className="btn"
                disabled={busy !== null || !(values[which] ?? '').trim()}
                onClick={() => void setKey(which, false)}
              >
                {t('integrations.keys.setBtn')}
              </button>
              <button
                type="button"
                className="btn"
                disabled={busy !== null}
                onClick={() => {
                  if (!set || confirm(t('integrations.keys.confirmReplace', { label: label.toLowerCase() }))) void setKey(which, true);
                }}
              >
                {t('integrations.keys.generate')}
              </button>
            </div>
          </div>
        );
      })}
      <Msg msg={msg} />
    </section>
  );
}
