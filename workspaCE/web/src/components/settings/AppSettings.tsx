import { useState } from 'react';
import type { SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { orNull, str } from './draft.ts';
import { Field, Toggle } from './fields.tsx';

export function AppSettings({ app, onSaved }: { app: Record<string, unknown>; onSaved: (i: SettingsInfo) => void }) {
  const [v, setV] = useState(() => ({
    model: str(app['claude.model']),
    executable: str(app['claude.executable']),
    vaultPath: str(app.vaultPath),
    reposRoot: str(app.reposRoot),
    remote: app['remote.enabled'] !== false,
    port: typeof app['remote.port'] === 'number' ? String(app['remote.port']) : '',
  }));
  const [msg, setMsg] = useState<string | null>(null);
  const save = async () => {
    setMsg(null);
    try {
      const next = await api<SettingsInfo>('/api/settings/app', {
        json: {
          'claude.model': orNull(v.model),
          'claude.executable': orNull(v.executable),
          vaultPath: orNull(v.vaultPath),
          reposRoot: orNull(v.reposRoot),
          'remote.enabled': v.remote,
          'remote.port': v.port.trim() ? Number(v.port) : null,
        },
      });
      onSaved(next);
      setMsg(next.restartNeeded ? t('settings.app.savedRestart') : t('settings.app.saved'));
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  return (
    <section className="card">
      <div className="card-title">{t('settings.app.title')}</div>
      <div className="settings-grid">
        <Field
          label={t('settings.app.model')}
          hint={t('settings.app.modelHint')}
        >
          <input
            value={v.model}
            onChange={(e) => setV({ ...v, model: e.target.value })}
          />
        </Field>
        <Field
          label={t('settings.app.executable')}
          hint={t('settings.app.executableHint')}
        >
          <input
            value={v.executable}
            onChange={(e) => setV({ ...v, executable: e.target.value })}
          />
        </Field>
        <Field
          label={t('settings.app.vault')}
          hint={t('settings.app.restartHint')}
        >
          <input
            value={v.vaultPath}
            onChange={(e) => setV({ ...v, vaultPath: e.target.value })}
          />
        </Field>
        <Field
          label={t('settings.app.reposRoot')}
          hint={t('settings.app.reposRootHint')}
        >
          <input
            value={v.reposRoot}
            onChange={(e) => setV({ ...v, reposRoot: e.target.value })}
          />
        </Field>
        <Field
          label={t('settings.app.port')}
          hint={t('settings.app.restartHint')}
        >
          <input
            inputMode="numeric"
            value={v.port}
            placeholder="4318"
            onChange={(e) => setV({ ...v, port: e.target.value })}
          />
        </Field>
        <Toggle
          checked={v.remote}
          onChange={(x) => setV({ ...v, remote: x })}
          label={t('settings.app.remote')}
        />
      </div>
      <div className="settings-inline">
        <button
          type="button"
          className="btn"
          onClick={() => void save()}
        >
          {t('settings.app.save')}
        </button>
        {msg && <span className="small muted">{msg}</span>}
      </div>
    </section>
  );
}
