// Доска проекта с Redmine: одна доска на все репозитории, репозиторий — у задачи
// (`board/engine.rs` отдаёт `repos` и `cards`). Здесь — всё, что отличает её от доски рабочего
// проекта: полоса репозиториев с фильтром, чипы карточки (репозиторий, номер Redmine), выбор
// репозитория в диалоге задачи и «На доску» из задачи Redmine (`redmine_board.rs`). BoardView
// подключает эти части одной-двумя строками.
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { AgtxTask, Attachment, BoardState, RedmineIssue } from '../../../shared/types.ts';
import { api, errorText, useApi, useProjectsTick } from '../api.ts';
import { useDesk } from '../desk.ts';
import { Icon } from './Icon.tsx';

export interface RedmineRepoBoard {
  repo: string;
  path: string;
  error: string | null;
  tasks: number;
  active: number;
}

export interface RedmineCardLink {
  repo: string;
  redmine: number | null;
  redmineUrl: string | null;
  vectors: string[];
}

export interface RedmineBoardState extends BoardState {
  repos: RedmineRepoBoard[];
  cards: Record<string, RedmineCardLink>;
}

interface Filter {
  repo: string | null;
  vector: string | null;
}

// Фильтр и список репозиториев — общие для полосы, колонок и диалога задачи.
let filter: Filter = { repo: null, vector: null };
let repoNames: string[] = [];
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

function setFilter(f: Filter) {
  filter = f;
  emit();
}

function asRedmineBoard(board: BoardState | null | undefined): RedmineBoardState | null {
  return board && 'cards' in board ? (board as RedmineBoardState) : null;
}

/** Выбранный в полосе репозиторий (`null` — все): им же фильтруются карточки Redmine. */
export function useRedmineRepoFilter(): string | null {
  return useSyncExternalStore(subscribe, () => filter.repo);
}

/** Фильтр карточек доски задач Redmine; у остальных досок пропускает всё. */
export function useRedmineCardFilter(board: BoardState | null | undefined): (t: AgtxTask) => boolean {
  const f = useSyncExternalStore(subscribe, () => filter);
  const b = asRedmineBoard(board);
  // Та же функция, пока не сменились доска и фильтр: по ней доска узнаёт, что раскладку не пересчитывать.
  return useMemo(
    () => (t: AgtxTask) => {
      if (!b) return true;
      const link = b.cards[t.id];
      if (f.repo && link?.repo !== f.repo) return false;
      if (f.vector && !link?.vectors.includes(f.vector)) return false;
      return true;
    },
    [b, f],
  );
}

/** Полоса репозиториев над колонками: счётчики, фильтр по репозиторию и вектору.
 * `extra` — карточки задач Redmine (`RedmineBoardCards.tsx`): входят в счётчики. */
export function RedmineRepoStrip({ board, extra }: { board: BoardState | null | undefined; extra?: { total: number; byRepo: Record<string, number> } }) {
  const b = asRedmineBoard(board);
  const f = useSyncExternalStore(subscribe, () => filter);
  useEffect(() => {
    if (b) repoNames = b.repos.map((r) => r.repo);
  }, [b]);
  if (!b) return null;
  const vectors = [...new Set(Object.values(b.cards).flatMap((c) => c.vectors))].sort();
  return (
    <section className="card bh-strip">
      <div className="bh-strip-row">
        <button
          className={`chip action${f.repo === null ? ' on' : ''}`}
          onClick={() => setFilter({ ...f, repo: null })}
        >
          Все репозитории <span className="tgroup-count">{b.tasks.length + (extra?.total ?? 0)}</span>
        </button>
        {b.repos.map((r) => {
          const s = { text: r.active ? `в работе: ${r.active}` : 'своя доска', tone: r.active ? 'ok' : 'muted' };
          return (
            <button
              key={r.repo}
              className={`chip action bh-repo${f.repo === r.repo ? ' on' : ''}`}
              title={`${r.path}\n${s.text}${r.error ? `\n${r.error}` : ''}${r.active ? `\nв работе: ${r.active}` : ''}`}
              onClick={() => setFilter({ ...f, repo: f.repo === r.repo ? null : r.repo })}
            >
              <span className={`bh-dot ${s.tone}`} />
              {r.repo}
              <span className="tgroup-count">{r.tasks + (extra?.byRepo[r.repo] ?? 0)}</span>
            </button>
          );
        })}
      </div>
      {vectors.length > 0 && (
        <div className="bh-strip-row">
          <span className="muted small">Вектор:</span>
          {vectors.map((v) => (
            <button
              key={v}
              className={`chip tiny action${f.vector === v ? ' on' : ''}`}
              onClick={() => setFilter({ ...f, vector: f.vector === v ? null : v })}
            >
              {v}
            </button>
          ))}
        </div>
      )}
      <p className="muted small bh-strip-note">
        Одна доска на все репозитории проекта: у каждой задачи свой репозиторий, ветка и копия для агента.
      </p>
    </section>
  );
}

/** Чипы карточки: репозиторий и номер Redmine со ссылкой. */
export function RedmineCardChips({ board, task }: { board: BoardState | null | undefined; task: AgtxTask }) {
  const link = asRedmineBoard(board)?.cards[task.id];
  if (!link) return null;
  return (
    <span className="bh-chips">
      <span
        className="chip tiny accent bh-repo-chip"
        title="Репозиторий"
      >
        {link.repo}
      </span>
      {link.redmine !== null && (
        <a
          className="chip tiny bh-redmine-chip"
          href={link.redmineUrl ?? `#/tasks/${link.redmine}`}
          target="_blank"
          rel="noreferrer"
          title="Задача в Redmine"
        >
          #{link.redmine}
        </a>
      )}
      {link.redmine !== null && (
        <a
          className="chip tiny muted"
          href={`#/tasks/${link.redmine}`}
          title="Задача в панели"
        >
          в панели
        </a>
      )}
    </span>
  );
}

/** Репозиторий новой задачи на доске проекта с Redmine (у других досок не показывается). */
export function RedmineRepoField({ projectId, value, onChange }: { projectId: string; value: string; onChange: (v: string) => void }) {
  const names = useSyncExternalStore(subscribe, () => repoNames);
  const projects = useApi<{ id: string; features: { redmine: boolean } }[]>('/api/projects', useProjectsTick());
  if (!projects.data?.find((p) => p.id === projectId)?.features.redmine) return null;
  return (
    <label className="field">
      <span>Репозиторий: в нём создастся ветка и копия для агента</span>
      <select
        className="select"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      >
        <option value="">— выберите —</option>
        {names.map((n) => (
          <option
            key={n}
            value={n}
          >
            {n}
          </option>
        ))}
      </select>
    </label>
  );
}

interface Preview {
  issue: RedmineIssue;
  title: string;
  description: string;
  attachments: Attachment[];
  note: { path: string; obsidianUrl: string } | null;
  choice: { suggested: string[]; available: string[]; ambiguous: boolean };
  existing: { id: string; title: string; status: string }[];
}

/** «На доску» в задаче Redmine: открывает диалог, если у проекта с Redmine есть доска. */
export function ToRedmineBoard({ taskId, hasRedmine }: { taskId: number; hasRedmine: boolean }) {
  const projects = useApi<{ id: string; features: { board: boolean; redmine: boolean } }[]>('/api/projects', useProjectsTick());
  const [open, setOpen] = useState(false);
  const target = projects.data?.find((p) => p.features.redmine && p.features.board);
  if (!target || !hasRedmine) return null;
  return (
    <>
      <button
        className="btn"
        onClick={() => setOpen(true)}
        title="Завести задачу на доске проекта"
      >
        <Icon name="terminal" /> На доску
      </button>
      {open && (
        <ToBoardDialog
          taskId={taskId}
          projectId={target.id}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

export function ToBoardDialog({ taskId, projectId, onClose }: { taskId: number; projectId: string; onClose: () => void }) {
  const { notify } = useDesk();
  const dialog = useRef<HTMLDialogElement>(null);
  const preview = useApi<Preview>(`/api/p/${encodeURIComponent(projectId)}/redmine/${taskId}/board`);
  const [repos, setRepos] = useState<string[] | null>(null);
  const [title, setTitle] = useState<string | null>(null);
  const [description, setDescription] = useState<string | null>(null);
  const [withFiles, setWithFiles] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const p = preview.data;

  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  // Один подходящий репозиторий — выбран сразу; несколько или ни одного — выбирает владелец.
  const chosen = repos ?? (p && !p.choice.ambiguous ? p.choice.suggested : []);

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const res = await api<{ created: { id: string }[] }>(`/api/p/${encodeURIComponent(projectId)}/redmine/${taskId}/board`, {
        json: { repos: chosen, title: title ?? undefined, description: description ?? undefined, attachments: withFiles },
      });
      notify(res.created.length > 1 ? `На доске ${res.created.length} задачи — по одной на репозиторий` : 'Задача в Backlog доски проекта', 'ok');
      dialog.current?.close();
      location.hash = `#/p/${encodeURIComponent(projectId)}/board`;
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <dialog
      ref={dialog}
      className="dialog bh-dialog"
      onClose={onClose}
    >
      <h2>Задача #{taskId} на доску проекта</h2>
      {preview.loading && !p && <span className="spinner small" />}
      {preview.error && <div className="banner error">{preview.error}</div>}
      {p && (
        <>
          {p.existing.length > 0 && (
            <div className="banner warn">
              Уже на доске:{' '}
              {p.existing.map((e) => `${e.id.split(':')[0]} · ${e.status}`).join(', ')}
            </div>
          )}
          <fieldset className="field">
            <span>
              Репозиторий
              {p.issue.vectors.length > 0 && ` (вектор ${p.issue.vectors.join(' · ')})`}
              {p.choice.ambiguous &&
                (p.choice.suggested.length > 1
                  ? ': вектор ведёт в несколько — выберите один или несколько (задача на каждый)'
                  : ': подсказок нет — выберите')}
            </span>
            <div className="dep-list">
              {p.choice.available.map((r) => (
                <label
                  key={r}
                  className="inline-check small"
                >
                  <input
                    type="checkbox"
                    checked={chosen.includes(r)}
                    onChange={(e) => setRepos(e.target.checked ? [...chosen, r] : chosen.filter((x) => x !== r))}
                  />
                  {r}
                  {p.choice.suggested.includes(r) && <span className="chip tiny guess">по вектору</span>}
                </label>
              ))}
            </div>
          </fieldset>
          <label className="field">
            <span>Заголовок (номер Redmine в начале связывает карточку с задачей)</span>
            <input
              value={title ?? p.title}
              onChange={(e) => setTitle(e.target.value)}
            />
          </label>
          <label className="field">
            <span>Описание для агента</span>
            <textarea
              rows={8}
              value={description ?? p.description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </label>
          {p.attachments.length > 0 && (
            <label className="inline-check small">
              <input
                type="checkbox"
                checked={withFiles}
                onChange={(e) => setWithFiles(e.target.checked)}
              />
              Скачать вложения ({p.attachments.map((a) => a.filename).join(', ')}) — пути попадут в описание
            </label>
          )}
        </>
      )}
      {error && <div className="banner error">{error}</div>}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn primary"
          disabled={!p || chosen.length === 0 || saving}
          onClick={() => void save()}
        >
          {saving && <span className="spinner small" />}
          {chosen.length > 1 ? `Добавить ${chosen.length} задачи в Backlog` : 'Добавить в Backlog'}
        </button>
      </div>
    </dialog>
  );
}
