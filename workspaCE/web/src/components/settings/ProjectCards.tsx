import { useState } from 'react';
import type { ProdMcpStatus, ProjectSettings, SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText, useApi } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { ProdMcpDialog } from '../ProdMcp.tsx';
import type { Draft } from './draft.ts';
import { Field, Toggle } from './fields.tsx';

export function RedmineCard({
  project,
  d,
  set,
  info,
  onSecrets,
}: {
  project: ProjectSettings;
  d: Draft;
  set: <K extends keyof Draft>(k: K, v: Draft[K]) => void;
  info: SettingsInfo;
  onSecrets: () => void;
}) {
  const [key, setKey] = useState('');
  const [keySet, setKeySet] = useState(project.secrets.redmineApiKey);
  const [msg, setMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const saveKey = async (value: string | null) => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api<{ secrets: { redmineApiKey: boolean } }>(`/api/settings/projects/${project.id}/secrets`, { json: { redmineApiKey: value } });
      setKeySet(r.secrets.redmineApiKey);
      setKey('');
      setMsg(value ? t('settings.redmine.keySaved') : t('settings.redmine.keyRemoved'));
      onSecrets();
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const check = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api<{ ok: boolean; message: string }>(`/api/p/${project.id}/redmine/check`, { method: 'POST' });
      setMsg(r.message);
    } catch (e) {
      setMsg(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const legacy = typeof project.redmine === 'object' && project.redmine?.envFallback;
  const first = info.redmineProject === project.id;
  return (
    <section className="card">
      <div className="card-title">Redmine</div>
      <Toggle
        checked={d.redmine}
        onChange={(v) => set('redmine', v)}
        label={t('settings.redmine.tasks')}
        hint={t('settings.redmine.tasksHint')}
      />
      {d.redmine && (
        <>
          <div className="settings-grid">
            <Field label={t('settings.redmine.url')}>
              <input
                value={d.redmineUrl}
                placeholder="https://redmine.example.com"
                onChange={(e) => set('redmineUrl', e.target.value)}
              />
            </Field>
            <Field
              label={t('settings.redmine.apiKey')}
              hint={keySet ? t('settings.redmine.keyIsSet') : legacy ? t('settings.redmine.keyLegacy') : t('settings.redmine.keyNotSet')}
            >
              <div className="settings-inline">
                <input
                  type="password"
                  autoComplete="off"
                  value={key}
                  placeholder={keySet ? '••••••••' : t('settings.redmine.keyPaste')}
                  onChange={(e) => setKey(e.target.value)}
                />
                <button
                  type="button"
                  className="btn small"
                  disabled={busy || !key.trim()}
                  onClick={() => void saveKey(key)}
                >
                  {t('settings.redmine.set')}
                </button>
                {keySet && (
                  <button
                    type="button"
                    className="btn ghost small"
                    disabled={busy}
                    onClick={() => void saveKey(null)}
                  >
                    {t('settings.redmine.remove')}
                  </button>
                )}
              </div>
            </Field>
          </div>
          <div className="settings-inline">
            <button
              type="button"
              className="btn ghost small"
              disabled={busy || !project.running}
              onClick={() => void check()}
              title={project.running ? t('settings.redmine.checkTitle') : t('settings.redmine.afterRestart')}
            >
              {t('settings.redmine.check')}
            </button>
            {msg && <span className="small">{msg}</span>}
          </div>
          {!first && info.redmineProject && (
            <p className="muted small">{t('settings.redmine.firstOnly')}</p>
          )}
          <details className="settings-more">
            <summary>{t('settings.redmine.more')}</summary>
            <div className="settings-grid">
              <Field label={t('settings.redmine.tasksDir')}>
                <input
                  value={d.vaultTasks}
                  placeholder={t('settings.redmine.tasksDirPh')}
                  onChange={(e) => set('vaultTasks', e.target.value)}
                />
              </Field>
              <Field label={t('settings.redmine.projectsDir')}>
                <input
                  value={d.vaultProjects}
                  placeholder={t('settings.redmine.projectsDirPh')}
                  onChange={(e) => set('vaultProjects', e.target.value)}
                />
              </Field>
              <Field label={t('settings.redmine.planFile')}>
                <input
                  value={d.vaultPlan}
                  placeholder={t('settings.redmine.planFilePh')}
                  onChange={(e) => set('vaultPlan', e.target.value)}
                />
              </Field>
              <Field
                label={t('settings.redmine.hints')}
                wide
              >
                <textarea
                  rows={6}
                  className="mono"
                  value={d.hints}
                  onChange={(e) => set('hints', e.target.value)}
                />
              </Field>
            </div>
          </details>
        </>
      )}
    </section>
  );
}

export function ProdMcpCard({ project, d, set }: { project: ProjectSettings; d: Draft; set: <K extends keyof Draft>(k: K, v: Draft[K]) => void }) {
  const [open, setOpen] = useState(false);
  const base = `/api/p/${project.id}/prod-mcp`;
  const active = project.running && project.prodMcp === true;
  const status = useApi<ProdMcpStatus>(active ? base : null, open ? 1 : 0);
  return (
    <section className="card">
      <div className="card-title">{t('settings.prodMcp.title')}</div>
      <Toggle
        checked={d.prodMcp}
        onChange={(v) => set('prodMcp', v)}
        label={t('settings.prodMcp.label')}
        hint={t('settings.prodMcp.hint')}
      />
      {active && status.data && (
        <div className="settings-inline">
          <span className="small muted">{status.data.kinds.map((k) => `${k.label}: ${k.servers.length ? t('settings.prodMcp.present') : t('settings.prodMcp.absent')}`).join(' · ')}</span>
          <button
            type="button"
            className="btn ghost small"
            onClick={() => setOpen(true)}
          >
            {t('settings.prodMcp.servers')}
          </button>
        </div>
      )}
      {d.prodMcp && !active && <p className="muted small">{t('settings.prodMcp.afterRestart')}</p>}
      {open && (
        <ProdMcpDialog
          base={base}
          status={status.data}
          onChanged={() => void status.reload()}
          onClose={() => setOpen(false)}
        />
      )}
    </section>
  );
}
