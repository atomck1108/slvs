import { useEffect, useRef, useState } from 'react';
import type { TaskNote, TaskSummary } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { useDesk } from '../desk.ts';
import { trackerTone } from '../format.ts';
import { t } from '../i18n/index.ts';

const TRANSLIT: Record<string, string> = {
  а: 'a', б: 'b', в: 'v', г: 'g', д: 'd', е: 'e', ё: 'e', ж: 'zh', з: 'z', и: 'i', й: 'y', к: 'k', л: 'l', м: 'm', // i18n-ok: transliteration table of Russian letters
  н: 'n', о: 'o', п: 'p', р: 'r', с: 's', т: 't', у: 'u', ф: 'f', х: 'h', ц: 'c', ч: 'ch', ш: 'sh', щ: 'sch', ъ: '', // i18n-ok: transliteration table of Russian letters
  ы: 'y', ь: '', э: 'e', ю: 'yu', я: 'ya', // i18n-ok: transliteration table of Russian letters
};

function slug(title: string): string {
  return [...title.toLowerCase()]
    .map((ch) => TRANSLIT[ch] ?? ch)
    .join('')
    .replace(/[^a-z0-9]+/g, '-')
    .split('-')
    .filter(Boolean)
    .slice(0, 4)
    .join('-');
}

export function NewNoteDialog({
  task,
  onClose,
  onCreated,
}: {
  task: TaskSummary;
  onClose: () => void;
  onCreated: (note: TaskNote) => void;
}) {
  const { repos, notify } = useDesk();
  const [title, setTitle] = useState(task.redmine?.subject ?? task.title);
  const [projects, setProjects] = useState<string[]>(task.projects.filter((p) => p.known).map((p) => p.name));
  const prefix = trackerTone(task.redmine?.tracker) === 'bug' ? 'fix' : 'feat';
  const [branch, setBranch] = useState(task.branches[0]?.branch ?? `${prefix}/${task.id}-${slug(task.redmine?.subject ?? '')}`);
  const [addToPlan, setAddToPlan] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const dialog = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const toggle = (name: string) =>
    setProjects(projects.includes(name) ? projects.filter((p) => p !== name) : [...projects, name]);

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      const note = await api<TaskNote>(`/api/tasks/${task.id}/note`, {
        json: { title, projects, branch: branch.trim() || null, addToPlan },
      });
      notify(t('stats.note.created', { path: note.relPath }), 'ok');
      onCreated(note);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const file = `Задачи/${task.id} ${title || '…'}.md`; // i18n-ok: real folder name in the Obsidian vault
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <form
        method="dialog"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <h2>{t('stats.note.title', { id: task.id })}</h2>
        <p className="muted small">
          {t('stats.note.hint', { file, action: t('board.prompt.intake.label') })}
        </p>
        <label className="field">
          <span>{t('stats.note.shortTitle')}</span>
          <input
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            required
            autoFocus
          />
        </label>
        <div className="field">
          <span>{t('stats.note.projects')}</span>
          <div className="checks">
            {[...repos.keys()].map((name) => (
              <label
                key={name}
                className={`check-chip${projects.includes(name) ? ' on' : ''}`}
              >
                <input
                  type="checkbox"
                  checked={projects.includes(name)}
                  onChange={() => toggle(name)}
                />
                {name}
              </label>
            ))}
          </div>
        </div>
        <label className="field">
          <span>{t('stats.note.branch')}</span>
          <input
            value={branch}
            onChange={(e) => setBranch(e.target.value)}
            className="mono"
          />
        </label>
        <label className="inline-check">
          <input
            type="checkbox"
            checked={addToPlan}
            onChange={(e) => setAddToPlan(e.target.checked)}
          />
          {t('stats.note.addToPlan')}
        </label>
        {error && <div className="banner error">{error}</div>}
        <div className="dialog-actions">
          <button
            type="button"
            className="btn ghost"
            onClick={() => dialog.current?.close()}
          >
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={busy || !title.trim()}
          >
            {busy ? t('stats.note.creating') : t('stats.note.create')}
          </button>
        </div>
      </form>
    </dialog>
  );
}
