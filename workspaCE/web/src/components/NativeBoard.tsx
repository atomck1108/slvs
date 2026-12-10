// Доска S.L.V.S.: знания проекта, дифф и чат задачи (куратор — в панели Claude).
import { useEffect, useRef, useState } from 'react';
import type { AgtxTask } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useDesk } from '../desk.ts';
import { t as tr } from '../i18n/index.ts';
import { AttachButton, AttachList, useAttachments } from './Attachments.tsx';
import { Icon } from './Icon.tsx';

interface Knowledge {
  instructions: string;
  files: { name: string; path: string; size: number }[];
  dir: string;
}

/** Знания проекта: инструкции (к промпту куратора и агентов) и файлы проекта. */
export function ProjectKnowledge({ projectId, open }: { projectId: string; open?: boolean }) {
  const { notify } = useDesk();
  const [tick, setTick] = useState(0);
  const k = useApi<Knowledge>(`/api/p/${projectId}/board/knowledge`, tick);
  const [text, setText] = useState<string | null>(null);
  const attach = useAttachments((t) => notify(t, 'error'));
  const [busy, setBusy] = useState(false);
  const value = text ?? k.data?.instructions ?? '';

  const save = async (body: Record<string, unknown>, ok: string) => {
    setBusy(true);
    try {
      await api(`/api/p/${projectId}/board/knowledge`, { json: body });
      notify(ok, 'ok');
      setText(null);
      attach.clear();
      setTick((t) => t + 1);
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <details
      className="knowledge"
      open={open}
    >
      <summary className="small">
        {tr('board.knowledge.title')} {k.data ? `(${k.data.files.length})` : ''}
      </summary>
      <label className="field">
        <span className="small muted">{tr('board.knowledge.instructionsHint')}</span>
        <textarea
          value={value}
          rows={4}
          onChange={(e) => setText(e.target.value)}
        />
      </label>
      <div className="goal-actions">
        <button
          className="btn small"
          disabled={busy || text === null}
          onClick={() => void save({ instructions: value }, tr('board.knowledge.instructionsSaved'))}
        >
          {tr('board.knowledge.saveInstructions')}
        </button>
      </div>
      <div className="field">
        <span className="small muted">{tr('board.knowledge.filesHint')}{k.data ? ` · ${k.data.dir}` : ''}</span>
        <ul className="knowledge-files">
          {k.data?.files.map((f) => (
            <li key={f.name}>
              <code>{f.name}</code> <span className="muted small">{tr('common.size.kb', { n: Math.max(1, Math.round(f.size / 1024)) })}</span>
              <button
                className="icon-btn"
                title={tr('board.knowledge.removeFile')}
                disabled={busy}
                onClick={() => void save({ remove: [f.name] }, tr('board.knowledge.fileRemoved'))}
              >
                <Icon name="x" />
              </button>
            </li>
          ))}
        </ul>
        <AttachList
          files={attach.files}
          onRemove={attach.remove}
        />
        <div className="goal-actions">
          <AttachButton
            onFiles={(f) => void attach.add(f)}
            disabled={busy}
          />
          <button
            className="btn small"
            disabled={busy || attach.files.length === 0}
            onClick={() =>
              void (async () => {
                const files = await attach.payload();
                await save({ files }, tr('board.knowledge.filesAdded'));
              })()
            }
          >
            {tr('board.knowledge.addFiles')}
          </button>
        </div>
      </div>
    </details>
  );
}

interface Diff {
  base: string;
  branch: string;
  ahead: number;
  stat: string;
  dirty: string[];
}

/** Дифф ветки задачи против рабочей ветки (политика ask: влить вручную). */
export function DiffDialog({ projectId, task, onClose }: { projectId: string; task: AgtxTask; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const diff = useApi<Diff>(`/api/p/${projectId}/board/tasks/${task.id}/diff`);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const d = diff.data;
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <h2>{tr('board.diff.title', { title: task.title })}</h2>
      {diff.error && <div className="banner error">{diff.error}</div>}
      {d && (
        <>
          <p className="small">
            <code>{d.branch}</code> → <code>{d.base}</code>: {tr('board.diff.commits', { n: d.ahead })}
            {d.dirty.length > 0 && <span className="warn"> · {tr('board.diff.dirty', { n: d.dirty.length })}</span>}
          </p>
          <pre className="diff-stat">{d.stat || tr('board.diff.noChanges')}</pre>
          <p className="muted small">
            {tr('board.diff.mergeManually')} <code>git merge --no-ff {d.branch}</code> {tr('board.diff.into')} {d.base}.
          </p>
        </>
      )}
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {tr('common.close')}
        </button>
      </div>
    </dialog>
  );
}
