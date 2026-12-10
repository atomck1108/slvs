import { useEffect, useState } from 'react';
import type { AgtxTask, BoardState, ProjectInfo } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import type { DeskContextValue } from '../../desk.ts';
import { t as tr } from '../../i18n/index.ts';
import { effectiveFrozen, reconcileFrozen } from '../BoardPriority.tsx';

/** Заморозка задач доски: нажатое состояние до ответа сервера и сам запрос. */
export function useFrozenTasks({
  project,
  data,
  board,
  setBusy,
  notify,
}: {
  project: ProjectInfo;
  data: BoardState | null;
  board: { reload: (fresh?: boolean) => Promise<void> };
  setBusy: (key: string | null) => void;
  notify: DeskContextValue['notify'];
}) {
  // Нажатая заморозка видна сразу (кнопка меняется до ответа); доска с сервера её подтверждает.
  const [frozenPending, setFrozenPending] = useState<Record<string, boolean>>({});
  useEffect(() => {
    if (data) setFrozenPending((p) => reconcileFrozen(p, data.tasks));
  }, [data]);
  const isFrozen = (t: AgtxTask) => effectiveFrozen(t, frozenPending);
  const freeze = async (t: AgtxTask, frozen: boolean) => {
    setFrozenPending((p) => ({ ...p, [t.id]: frozen }));
    setBusy(`${t.id}:freeze`);
    try {
      await api(`/api/p/${project.id}/board/tasks/${encodeURIComponent(t.id)}/freeze`, { json: { frozen } });
      notify(frozen ? tr('board.frozen.on') : tr('board.frozen.off'), 'ok');
      await board.reload(true);
    } catch (e) {
      setFrozenPending((p) => {
        const n = { ...p };
        delete n[t.id];
        return n;
      });
      notify(errorText(e), 'error');
    } finally {
      setBusy(null);
    }
  };
  return { isFrozen, freeze };
}
