import { useEffect, useRef, useState } from 'react';
import type { TaskNote, TaskSummary } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { useDesk } from '../desk.ts';
import { trackerTone } from '../format.ts';

const TRANSLIT: Record<string, string> = {
  а: 'a', б: 'b', в: 'v', г: 'g', д: 'd', е: 'e', ё: 'e', ж: 'zh', з: 'z', и: 'i', й: 'y', к: 'k', л: 'l', м: 'm',
  н: 'n', о: 'o', п: 'p', р: 'r', с: 's', т: 't', у: 'u', ф: 'f', х: 'h', ц: 'c', ч: 'ch', ш: 'sh', щ: 'sch', ъ: '',
  ы: 'y', ь: '', э: 'e', ю: 'yu', я: 'ya',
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
      notify(`Заметка создана: ${note.relPath}`, 'ok');
      onCreated(note);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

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
        <h2>Заметка в Obsidian · #{task.id}</h2>
        <p className="muted small">
          Файл «Задачи/{task.id} {title || '…'}.md» по шаблону задачи. Ветки панель не создаёт — это делает Claude по
          «Взять в работу».
        </p>
        <label className="field">
          <span>Короткое название</span>
          <input
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            required
            autoFocus
          />
        </label>
        <div className="field">
          <span>Проекты</span>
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
          <span>Ветка (для заметки)</span>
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
          Добавить в «План работ» и в заметки проектов
        </label>
        {error && <div className="banner error">{error}</div>}
        <div className="dialog-actions">
          <button
            type="button"
            className="btn ghost"
            onClick={() => dialog.current?.close()}
          >
            Отмена
          </button>
          <button
            type="submit"
            className="btn primary"
            disabled={busy || !title.trim()}
          >
            {busy ? 'Создаю…' : 'Создать заметку'}
          </button>
        </div>
      </form>
    </dialog>
  );
}
