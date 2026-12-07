import { useEffect, useRef, useState } from 'react';
import { ProjectKnowledge } from '../NativeBoard.tsx';
import type { ClearKind } from './chatRoles.ts';

/** «Продолжить» после оборванного хода. */
export const CONTINUE_TEXT =
  'Предыдущий ход оборвался посреди вызова инструмента: результат мог не дойти. Проверь, что уже сделано, и продолжи с того места, где остановился.';

/** Подтверждение «Очистить историю»: прежний разговор — в старые чаты или удалить совсем. */
export function ClearHistoryDialog({
  kind,
  title,
  working,
  onConfirm,
  onClose,
}: {
  kind: ClearKind;
  title: string;
  working: boolean;
  onConfirm: (dropOld: boolean) => void;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [drop, setDrop] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const blocked = kind === 'task' && working;
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <h2>Очистить историю {title}?</h2>
      <p className="small">
        Текущий процесс закроется, разговор уйдёт в «Чаты проекта» (его можно прочитать, удалить
        {kind === 'curator' ? ' или снова сделать куратором' : ''}), а на его месте начнётся новый.
        {kind === 'curator' && ' Знания проекта (инструкции, файлы) и доска остаются.'}
      </p>
      {kind === 'task' && (
        <p className="small warn">
          Агент задачи потеряет контекст разговора: текущая фаза (Planning, Running или Review) начнётся заново в новой
          сессии. Ветка, worktree и коммиты остаются.
        </p>
      )}
      {blocked && <div className="banner warn">Агент сейчас работает — сначала остановите его («Стоп» на карточке).</div>}
      <label className="inline-check">
        <input
          type="checkbox"
          checked={drop}
          onChange={(e) => setDrop(e.target.checked)}
        />{' '}
        удалить прежний разговор совсем (10 секунд можно отменить)
      </label>
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn danger"
          disabled={blocked}
          onClick={() => onConfirm(drop)}
        >
          Очистить историю
        </button>
      </div>
    </dialog>
  );
}

/**
 * «Завершить сессию…» из меню «⋯»: только с подтверждением — процесс CLI останавливается, идущий ход
 * прерывается; разговор остаётся и продолжается позже («Продолжить разговор»).
 */
export function EndSessionDialog({ who, running, onConfirm, onClose }: { who: 'curator' | 'task' | 'chat'; running: boolean; onConfirm: () => void; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const name = who === 'curator' ? 'куратора' : who === 'task' ? 'агента задачи' : 'этого чата';
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <h2>Завершить сессию {name}?</h2>
      <p className="small">
        Процесс Claude Code остановится{running ? ', идущий ход прервётся на середине' : ''}. Разговор сохранится: его можно продолжить
        позже кнопкой «Продолжить разговор» (или сообщением).
      </p>
      {who === 'curator' && <p className="small warn">Куратор перестанет получать заметки доски, пока его не продолжат.</p>}
      {who === 'task' && running && <p className="small warn">Агент сейчас работает: фаза задачи встанет, пока её не вернут в работу.</p>}
      <p className="muted small">Чтобы просто остановить ход, а не процесс, есть кнопка «Стоп» у поля ввода.</p>
      <div className="dialog-actions">
        <button
          className="btn"
          autoFocus
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
        <button
          className="btn danger"
          onClick={onConfirm}
        >
          Завершить сессию
        </button>
      </div>
    </dialog>
  );
}

/** Чат куратора удалить нельзя: вместо этого — починить. */
export function CuratorRepairDialog({ onRestart, onReset, onClose }: { onRestart: () => void; onReset: () => void; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <h2>Это чат куратора проекта</h2>
      <p className="small">
        Удалить его нельзя — куратор у проекта один. Если он сломался (например, пропали инструменты доски), его можно
        починить:
      </p>
      <div className="dialog-actions column">
        <button
          className="btn primary"
          onClick={onRestart}
        >
          Перезапустить куратора с тем же разговором
        </button>
        <button
          className="btn"
          onClick={onReset}
        >
          Очистить историю куратора (прежний разговор — в «Чаты проекта»)
        </button>
        <button
          className="btn ghost"
          onClick={() => dialog.current?.close()}
        >
          Отмена
        </button>
      </div>
    </dialog>
  );
}

/** «Знания проекта» из шапки панели. */
export function KnowledgeDialog({ projectId, onClose }: { projectId: string; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <h2>Знания проекта</h2>
      <ProjectKnowledge
        projectId={projectId}
        open
      />
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          Закрыть
        </button>
      </div>
    </dialog>
  );
}
