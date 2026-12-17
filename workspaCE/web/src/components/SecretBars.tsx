import { useApprovals } from './Approvals.tsx';
import { SecretFileForm } from './SecretFileForm.tsx';
import { t } from '../i18n/index.ts';

/** Запросы секретного файла этого проекта — формой над полем ввода чата (та же карточка, что в «Нужны решения»). */
export function SecretBars({ projectId }: { projectId: string }) {
  const { rows, markDone } = useApprovals();
  const mine = rows.filter((r) => r.approval.kind === 'secret' && r.approval.projectId === projectId);
  if (!mine.length) return null;
  return (
    <>
      {mine.map(({ approval: a, note }) => (
        <div
          key={a.id}
          className="banner secret-bar"
          role="group"
          aria-label={t('board.approvals.kind.secret')}
        >
          {note !== null ? (
            <span className="secret-note">{note}</span>
          ) : (
            <SecretFileForm
              id={a.id}
              onDone={(n) => markDone(a.id, n)}
            />
          )}
        </div>
      ))}
    </>
  );
}
