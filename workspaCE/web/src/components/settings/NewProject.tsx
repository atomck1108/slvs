import { useState } from 'react';
import type { SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { t } from '../../i18n/index.ts';
import { defaultCloneDir, nameFromSource, slug, type ProjectSource } from '../../projectSource.ts';
import { Field } from './fields.tsx';

const SOURCES: ProjectSource[] = ['folder', 'github', 'gitlab'];
const sourceLabel = (s: ProjectSource): string => (s === 'folder' ? t('settings.newProject.folder') : s === 'github' ? 'GitHub' : 'GitLab');

/**
 * Новый проект: папка, GitHub или GitLab (`POST /api/settings/projects`). Та же форма — в Настройках и
 * в мастере первого запуска; `stay` — после создания остаться на месте (мастер идёт дальше сам).
 */
export function NewProject({ onCreated, stay = false }: { onCreated: (i: SettingsInfo) => void; stay?: boolean }) {
  const [source, setSource] = useState<ProjectSource>('folder');
  const [id, setId] = useState('');
  const [name, setName] = useState('');
  const [idTouched, setIdTouched] = useState(false);
  const [nameTouched, setNameTouched] = useState(false);
  const [path, setPath] = useState('');
  const [url, setUrl] = useState('');
  const [dir, setDir] = useState('');
  const [dirTouched, setDirTouched] = useState(false);
  const [token, setToken] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const clone = source !== 'folder';

  // Название и id подставляются из папки или ссылки, пока владелец не набрал свои.
  const fill = (from: string, nextName?: string) => {
    const n = nextName ?? (nameTouched ? name : nameFromSource(from));
    if (!nameTouched || nextName !== undefined) setName(n);
    if (!idTouched) setId(n ? slug(n) : '');
  };
  const ready = clone ? !!url.trim() : !!path.trim() || !!name.trim();
  const autoPath = `~/Projects/${id.trim() || slug(name) || 'app'}`;
  const create = async () => {
    setBusy(true);
    setError(null);
    try {
      const body: Record<string, string> = { source };
      if (id.trim()) body.id = id.trim();
      if (name.trim()) body.name = name.trim();
      if (clone) {
        body.url = url.trim();
        if (dir.trim()) body.dir = dir.trim();
        if (token.trim()) body.token = token.trim();
      } else {
        if (path.trim()) body.path = path.trim();
      }
      const next = await api<SettingsInfo>('/api/settings/projects', { json: body });
      onCreated(next);
      const created = next.projects[next.projects.length - 1];
      if (created && !stay) location.hash = `#/p/${created.id}/settings`;
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">{t('settings.newProject.title')}</div>
      <div className="settings-inline">
        {SOURCES.map((o) => (
          <button
            key={o}
            type="button"
            className={`btn small ${source === o ? 'primary' : 'ghost'}`}
            onClick={() => {
              setSource(o);
              setError(null);
            }}
          >
            {sourceLabel(o)}
          </button>
        ))}
      </div>
      <p className="muted small">
        {clone
          ? t('settings.newProject.cloneHint')
          : t('settings.newProject.folderHint')}
      </p>
      <div className="settings-grid">
        {clone ? (
          <>
            <Field
              label={source === 'github' ? t('settings.newProject.urlGithub') : t('settings.newProject.urlGitlab')}
              hint={source === 'github' ? t('settings.newProject.urlHintGithub') : t('settings.newProject.urlHintGitlab')}
            >
              <input
                value={url}
                placeholder={source === 'github' ? t('settings.newProject.urlPhGithub') : t('settings.newProject.urlPhGitlab')}
                onChange={(e) => {
                  setUrl(e.target.value);
                  fill(e.target.value);
                  if (!dirTouched) setDir(defaultCloneDir(e.target.value));
                }}
              />
            </Field>
            <Field label={t('settings.newProject.cloneDir')} hint={t('settings.newProject.cloneDirHint')}>
              <input
                value={dir}
                placeholder={t('settings.newProject.cloneDirPh')}
                onChange={(e) => {
                  setDir(e.target.value);
                  setDirTouched(true);
                }}
              />
            </Field>
            <Field
              label={t('settings.newProject.token')}
              hint={source === 'gitlab' ? t('settings.newProject.tokenHintGitlab') : t('settings.newProject.tokenHintGithub')}
            >
              <input type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} />
            </Field>
          </>
        ) : (
          <Field label={t('settings.newProject.path')} hint={t('settings.newProject.pathHint')}>
            <input
              value={path}
              placeholder={autoPath}
              onChange={(e) => {
                setPath(e.target.value);
                fill(e.target.value);
              }}
            />
          </Field>
        )}
        <Field label={t('settings.newProject.name')}>
          <input
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              setNameTouched(true);
              fill('', e.target.value);
            }}
          />
        </Field>
        <Field label="id" hint={t('settings.newProject.idHint')}>
          <input
            value={id}
            onChange={(e) => {
              setId(e.target.value);
              setIdTouched(true);
            }}
          />
        </Field>
      </div>
      {error && <div className="banner error">{error}</div>}
      <div className="settings-inline">
        <button type="button" className="btn primary" disabled={busy || !ready} onClick={() => void create()}>
          {busy ? (clone ? t('settings.newProject.cloning') : t('settings.newProject.creating')) : t('settings.newProject.create')}
        </button>
      </div>
    </section>
  );
}
