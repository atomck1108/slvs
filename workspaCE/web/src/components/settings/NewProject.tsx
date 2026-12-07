import { useState } from 'react';
import type { SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { defaultCloneDir, nameFromSource, slug, type ProjectSource } from '../../projectSource.ts';
import { Field } from './fields.tsx';

const SOURCES: { id: ProjectSource; label: string }[] = [
  { id: 'folder', label: 'Папка на диске' },
  { id: 'github', label: 'GitHub' },
  { id: 'gitlab', label: 'GitLab' },
];

export function NewProject({ onCreated }: { onCreated: (i: SettingsInfo) => void }) {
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
  const ready = clone ? !!url.trim() : !!path.trim();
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
        body.path = path.trim();
      }
      const next = await api<SettingsInfo>('/api/settings/projects', { json: body });
      onCreated(next);
      const created = next.projects[next.projects.length - 1];
      if (created) location.hash = `#/p/${created.id}/settings`;
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">Новый проект</div>
      <div className="settings-inline">
        {SOURCES.map((o) => (
          <button
            key={o.id}
            type="button"
            className={`btn small ${source === o.id ? 'primary' : 'ghost'}`}
            onClick={() => {
              setSource(o.id);
              setError(null);
            }}
          >
            {o.label}
          </button>
        ))}
      </div>
      <p className="muted small">
        {clone
          ? 'Репозиторий скачивается в папку; закрытый — по токену или по входу в git на этой машине. Без Redmine, без автономии, git — вручную.'
          : 'Папка должна быть на этой машине; если это git-репозиторий, он станет репозиторием проекта. Без Redmine, без автономии, git — вручную.'}
      </p>
      <div className="settings-grid">
        {clone ? (
          <>
            <Field
              label={source === 'github' ? 'Ссылка на репозиторий GitHub' : 'Ссылка на репозиторий GitLab'}
              hint={source === 'github' ? 'https://… или git@…' : 'https://… или git@…; подойдёт и свой GitLab (gitlab.компания.ru)'}
            >
              <input
                value={url}
                placeholder={source === 'github' ? 'https://github.com/владелец/репозиторий' : 'https://gitlab.com/группа/репозиторий'}
                onChange={(e) => {
                  setUrl(e.target.value);
                  fill(e.target.value);
                  if (!dirTouched) setDir(defaultCloneDir(e.target.value));
                }}
              />
            </Field>
            <Field label="Папка для клона" hint="уже есть тот же репозиторий — возьмём её">
              <input
                value={dir}
                placeholder="~/Projects/репозиторий"
                onChange={(e) => {
                  setDir(e.target.value);
                  setDirTouched(true);
                }}
              />
            </Field>
            <Field
              label="Токен (необязательно)"
              hint={source === 'gitlab' ? 'для закрытого репозитория; сохранится секретом проекта' : 'для закрытого репозитория; нигде не сохраняется'}
            >
              <input type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} />
            </Field>
          </>
        ) : (
          <Field label="Папка проекта">
            <input
              value={path}
              placeholder="~/projects/app"
              onChange={(e) => {
                setPath(e.target.value);
                fill(e.target.value);
              }}
            />
          </Field>
        )}
        <Field label="Название">
          <input
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              setNameTouched(true);
              fill('', e.target.value);
            }}
          />
        </Field>
        <Field label="id" hint="латиница, цифры, «-»">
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
          {busy ? (clone ? 'Скачиваю…' : 'Создаю…') : 'Создать'}
        </button>
      </div>
    </section>
  );
}
