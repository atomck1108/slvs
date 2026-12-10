import { useEffect, useState } from 'react';
import type { ProjectSettings, SettingsInfo, UpdateStatus } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { Toggle } from './SettingsView.tsx';
import { t } from '../i18n/index.ts';

/**
 * «Добавить S.L.V.S. как проект» (`board/selfproj.rs`): доска улучшает саму панель в клоне, из которого
 * она поставлена. Скрыта, когда проект уже есть; без install.json — объяснение, как поставить из клона.
 */
export function SelfProjectCard({ info, onCreated }: { info: SettingsInfo; onCreated: (i: SettingsInfo) => void }) {
  const self = info.selfProject;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!self || self.added) return null;
  const add = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await api<SettingsInfo>('/api/settings/self-project', { json: {} });
      onCreated(next);
      location.hash = '#/p/slvs/settings';
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">{t('setup.self.title')}</div>
      {self.installed ? (
        <p className="muted small">
          {t('setup.self.installedBefore')}
          <code>{self.repo}</code>
          {t('setup.self.installedAfter', { branch: self.branch ?? '' })}
        </p>
      ) : (
        <p className="muted small">
          {t('setup.self.notInstalledBefore')}
          <code>desk-rs/scripts/install-linux.sh</code>
          {t('setup.self.notInstalledAfter')}
        </p>
      )}
      {error && <div className="banner error">{error}</div>}
      <div className="settings-inline">
        <button
          type="button"
          className="btn primary"
          disabled={busy || !self.installed}
          onClick={() => void add()}
        >
          {t('setup.self.add')}
        </button>
      </div>
    </section>
  );
}

const listOf = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : typeof v === 'string' ? v.split(/[,\s]+/).filter(Boolean) : []);

/**
 * «Свой репозиторий» (`update::connect_origin`): установка из архива живёт в клоне без origin —
 * человек подключает свой пустой репозиторий (GitHub, GitLab), исходники уходят туда, «Обновить»
 * и слияния задач дальше работают с ним. Показана только в проекте с клоном установки.
 */
export function OwnRepositoryCard({ projectId }: { projectId: string }) {
  const [status, setStatus] = useState<UpdateStatus | null>(null);
  const [url, setUrl] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    void api<UpdateStatus>('/api/update')
      .then((s) => {
        setStatus(s);
        if (s.originUrl) setUrl(s.originUrl);
      })
      .catch(() => {});
  }, []);
  if (!status?.configured || status.installProject !== projectId) return null;
  const connect = async () => {
    setBusy(true);
    setError(null);
    setNote(null);
    try {
      const next = await api<UpdateStatus>('/api/update/repository', { json: { url: url.trim() } });
      setStatus(next);
      if (next.originUrl) setUrl(next.originUrl);
      setNote(next.originUrl ? t('setup.own.connectedNote') : t('setup.own.connected'));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">{t('setup.own.title')}</div>
      <p className="muted small">
        {t('setup.own.leadBefore')}
        <code>{status.repo}</code>
        {t('setup.own.leadAfter')}
      </p>
      <p className="small muted">
        {t('setup.own.now')}{' '}
        {status.originUrl ? (
          <code>{status.originUrl}</code>
        ) : (
          t('setup.own.noOrigin')
        )}
      </p>
      <label className="field">
        <span>{t('setup.own.url')}</span>
        <input
          value={url}
          placeholder="https://github.com/you/slvs.git"
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && url.trim() && !busy) void connect();
          }}
        />
      </label>
      <div className="settings-inline">
        <button
          type="button"
          className="btn small primary"
          disabled={busy || !url.trim() || url.trim() === status.originUrl}
          onClick={() => void connect()}
        >
          {busy ? <span className="spinner small" /> : null}
          {t('setup.own.connect')}
        </button>
        {note && <span className="small muted">{note}</span>}
      </div>
      {error && (
        <div
          className="banner error"
          style={{ whiteSpace: 'pre-wrap' }}
        >
          {error}
        </div>
      )}
      <p className="muted small">
        {t('setup.own.authBefore')}
        <code>gh auth login</code>
        {t('setup.own.authMid')}
        <code>glab auth login</code>
        {t('setup.own.authAfter')}
      </p>
    </section>
  );
}

/**
 * «Защищённые пути и origin»: файлы, правки которых сливаются только с одобрения владельца
 * (`board/protected.rs`), и отправка слияний задач в origin (`pushMerges`). Действует сразу.
 */
export function ProtectedPathsCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const init = listOf(project.protectedPaths).join('\n');
  const [text, setText] = useState(init);
  const [push, setPush] = useState(project.pushMerges === true);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const save = async (patch: Record<string, unknown>) => {
    setBusy(true);
    setNote(null);
    try {
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { name: project.name, ...patch } }));
      setNote(t('setup.protected.saved'));
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const paths = text
    .split('\n')
    .map((s) => s.trim())
    .filter(Boolean);
  return (
    <section className="card">
      <div className="card-title">{t('setup.protected.title')}</div>
      <p className="muted small">
        {t('setup.protected.leadBefore')}
        <code>*</code>, <code>**</code>
        {t('setup.protected.leadMid')}
        <code>/</code>
        {t('setup.protected.leadAfter')}
      </p>
      <label className="field">
        <span>{t('setup.protected.paths')}</span>
        <textarea
          rows={6}
          value={text}
          placeholder={'/AGENTS.md\n.claude/**'}
          onChange={(e) => setText(e.target.value)}
        />
      </label>
      <div className="settings-inline">
        <button
          type="button"
          className="btn small primary"
          disabled={busy || text === init}
          onClick={() => void save({ protectedPaths: paths.length ? paths : null })}
        >
          {t('setup.protected.save')}
        </button>
        {note && <span className="small muted">{note}</span>}
      </div>
      <Toggle
        checked={push}
        onChange={(v) => {
          setPush(v);
          void save({ pushMerges: v ? true : null });
        }}
        label={t('setup.protected.push')}
        hint={
          project.git === 'merge'
            ? t('setup.protected.pushMerge')
            : t('setup.protected.pushOther')
        }
      />
    </section>
  );
}
