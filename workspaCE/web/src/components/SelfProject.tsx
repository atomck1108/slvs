import { useEffect, useState } from 'react';
import type { ProjectSettings, SettingsInfo, UpdateStatus } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { Toggle } from './SettingsView.tsx';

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
      <div className="card-title">S.L.V.S. как проект</div>
      {self.installed ? (
        <p className="muted small">
          Доска будет улучшать саму панель в клоне <code>{self.repo}</code> ({self.branch}): слияния — в эту ветку и в origin, проверки — clippy, тесты Rust и
          веба. Правки общего харнеса (AGENTS.md, CLAUDE.md, .claude, memory, scripts) уходят вам на одобрение. Всё можно поменять в настройках проекта.
        </p>
      ) : (
        <p className="muted small">
          S.L.V.S. поставлен не из git-клона (нет install.json). Поставьте его скриптом <code>desk-rs/scripts/install-linux.sh</code> из клона — тогда его можно
          добавить проектом.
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
          Добавить S.L.V.S. как проект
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
      setNote(next.originUrl ? 'Подключено: исходники отправлены, «Обновить» теперь берёт изменения отсюда' : 'Подключено');
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <div className="card-title">Свой репозиторий</div>
      <p className="muted small">
        S.L.V.S. работает в клоне <code>{status.repo}</code>. Подключите свой пустой репозиторий на GitHub или GitLab: исходники уйдут в него, слияния задач
        будут отправляться туда, а кнопка «Обновить» — брать изменения оттуда. Адрес можно поменять повторным подключением.
      </p>
      <p className="small muted">
        Сейчас:{' '}
        {status.originUrl ? (
          <code>{status.originUrl}</code>
        ) : (
          'origin не подключён — обновление ставит только локальные коммиты клона (например, слитые задачи доски).'
        )}
      </p>
      <label className="field">
        <span>Адрес репозитория (https или ssh)</span>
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
          Подключить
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
        Нужна авторизация git на этой машине: <code>gh auth login</code> (GitHub) или <code>glab auth login</code> (GitLab), либо ssh-ключ. Репозиторий должен
        быть пустым — без README и лицензии.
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
      setNote('Сохранено · действует сразу');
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
      <div className="card-title">Защищённые пути и origin</div>
      <p className="muted small">
        Агенты правят эти файлы в своём worktree, но слить такую задачу панель сама не даст: она встанет, а вам придёт карточка со списком файлов — «Разрешить» или
        «Отклонить». Шаблоны как у проверок (<code>*</code>, <code>**</code>); <code>/</code> в начале — только от корня репозитория. Пусто — ничего не защищено.
      </p>
      <label className="field">
        <span>Защищённые пути (по одному в строке)</span>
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
          Сохранить пути
        </button>
        {note && <span className="small muted">{note}</span>}
      </div>
      <Toggle
        checked={push}
        onChange={(v) => {
          setPush(v);
          void save({ pushMerges: v ? true : null });
        }}
        label="Отправлять слияния в origin"
        hint={
          project.git === 'merge'
            ? 'После слияния задачи рабочая ветка уходит в origin (git push, без force).'
            : 'Работает при политике git «merge»: сейчас панель задачи не вливает.'
        }
      />
    </section>
  );
}
