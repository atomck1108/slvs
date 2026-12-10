import { useEffect, useRef, useState } from 'react';
import { ProjectKnowledge } from '../NativeBoard.tsx';
import type { ClearKind } from './chatRoles.ts';
import { t, useLang } from '../../i18n/index.ts';

/** «Продолжить» после оборванного хода. */
export const CONTINUE_TEXT =
  'Предыдущий ход оборвался посреди вызова инструмента: результат мог не дойти. Проверь, что уже сделано, и продолжи с того места, где остановился.'; // i18n-ok: model prompt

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
  useLang();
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
      <h2>{t('chat.dialog.clearTitle', { title })}</h2>
      <p className="small">
        {kind === 'curator' ? t('chat.dialog.clearBodyCurator') : t('chat.dialog.clearBody')}
        {kind === 'curator' && ` ${t('chat.dialog.clearKeepsKnowledge')}`}
      </p>
      {kind === 'task' && (
        <p className="small warn">
          {t('chat.dialog.clearTaskWarn')}
        </p>
      )}
      {blocked && <div className="banner warn">{t('chat.dialog.clearBlocked')}</div>}
      <label className="inline-check">
        <input
          type="checkbox"
          checked={drop}
          onChange={(e) => setDrop(e.target.checked)}
        />{' '}
        {t('chat.dialog.dropOld')}
      </label>
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {t('common.cancel')}
        </button>
        <button
          className="btn danger"
          disabled={blocked}
          onClick={() => onConfirm(drop)}
        >
          {t('chat.dialog.clearConfirm')}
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
  useLang();
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const name = who === 'curator' ? t('chat.dialog.whoCurator') : who === 'task' ? t('chat.dialog.whoTask') : t('chat.dialog.whoChat');
  return (
    <dialog
      ref={dialog}
      className="dialog"
      onClose={onClose}
    >
      <h2>{t('chat.dialog.endTitle', { name })}</h2>
      <p className="small">
        {running ? t('chat.dialog.endBodyRunning') : t('chat.dialog.endBody')}
      </p>
      {who === 'curator' && <p className="small warn">{t('chat.dialog.endCurator')}</p>}
      {who === 'task' && running && <p className="small warn">{t('chat.dialog.endTask')}</p>}
      <p className="muted small">{t('chat.dialog.endStopHint')}</p>
      <div className="dialog-actions">
        <button
          className="btn"
          autoFocus
          onClick={() => dialog.current?.close()}
        >
          {t('common.cancel')}
        </button>
        <button
          className="btn danger"
          onClick={onConfirm}
        >
          {t('chat.dialog.endConfirm')}
        </button>
      </div>
    </dialog>
  );
}

/** Чат куратора удалить нельзя: вместо этого — починить. */
export function CuratorRepairDialog({ onRestart, onReset, onClose }: { onRestart: () => void; onReset: () => void; onClose: () => void }) {
  useLang();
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
      <h2>{t('chat.dialog.repairTitle')}</h2>
      <p className="small">
        {t('chat.dialog.repairBody')}
      </p>
      <div className="dialog-actions column">
        <button
          className="btn primary"
          onClick={onRestart}
        >
          {t('chat.dialog.repairRestart')}
        </button>
        <button
          className="btn"
          onClick={onReset}
        >
          {t('chat.dialog.repairReset')}
        </button>
        <button
          className="btn ghost"
          onClick={() => dialog.current?.close()}
        >
          {t('common.cancel')}
        </button>
      </div>
    </dialog>
  );
}

/** «Знания проекта» из шапки панели. */
export function KnowledgeDialog({ projectId, onClose }: { projectId: string; onClose: () => void }) {
  useLang();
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
      <h2>{t('chat.dialog.knowledge')}</h2>
      <ProjectKnowledge
        projectId={projectId}
        open
      />
      <div className="dialog-actions">
        <button
          className="btn"
          onClick={() => dialog.current?.close()}
        >
          {t('common.close')}
        </button>
      </div>
    </dialog>
  );
}
