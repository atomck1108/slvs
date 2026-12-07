import { useState } from 'react';
import { api, useApi } from '../../api.ts';
import { Chip, useAction, Msg } from './ui.tsx';

interface SyncReport {
  at: string;
  trigger: string;
  ok: boolean;
  dry: boolean;
  error: string | null;
  upstream: number;
  total: number;
  limit: number;
  added: string[];
  removed: string[];
  overLimit: string[];
  staleManual: string[];
  rejected?: string[];
  /** Модели изображений: отдельный список со своим лимитом (bothub_sync.rs, ImageReport). */
  images?: ImageSync;
}
interface ImageSync {
  before: string[];
  models: string[];
  upstream: number;
  total: number;
  limit: number;
  added: string[];
  removed: string[];
  overLimit: string[];
  rejected: string[];
  /** Флаг `image: true` возвращён (его стёрла прежняя сборка или редактор конфига). */
  flagged?: string[];
  error: string | null;
}
interface SyncState {
  auto: string[];
  rejected?: string[];
  imageAuto?: string[];
  imageRejected?: string[];
  last: SyncReport | null;
  limit: number;
  imageLimit?: number;
  everyHours: number;
}

const SYNC_TRIGGER: Record<string, string> = { start: 'при старте', schedule: 'по графику', manual: 'вручную' };

function syncTime(at: string): string {
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? at : d.toLocaleString('ru-RU', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
}

/** Автодобавление свежих моделей Bothub (`cliproxy_admin/bothub_sync.rs`): последняя сверка и кнопка. */
export function BothubSync({ tick, onSynced }: { tick: number; onSynced: () => void }) {
  const [t, setT] = useState(0);
  const data = useApi<SyncState>('/api/cliproxy/bothub-sync', tick + t);
  const { busy, msg, run } = useAction(() => {
    setT((x) => x + 1);
    onSynced();
  });
  const s = data.data;
  if (!s) return null;
  const last = s.last;
  const sync = () =>
    run('sync', async () => {
      const r = await api<SyncReport>('/api/cliproxy/admin/bothub-sync', { json: {} });
      if (!r.ok) throw new Error(r.error ?? 'Синхронизация не удалась');
      const ia = r.images?.added.length ?? 0;
      const ir = r.images?.removed.length ?? 0;
      const chat = r.added.length || r.removed.length ? `Добавлено ${r.added.length}, убрано ${r.removed.length}` : '';
      const img = ia || ir ? `изображений: +${ia}, −${ir}` : '';
      return [chat, img].filter(Boolean).join('; ') || 'Без изменений';
    });
  return (
    <div className="cpx-sync">
      <div className="small">
        <b>Автодобавление моделей</b>{' '}
        <span className="muted">
          · свежие и сильные, не больше {s.limit}, раз в {s.everyHours} ч · добавлено панелью {s.auto.length}
          {s.imageLimit ? ` · изображений не больше ${s.imageLimit}, добавлено ${s.imageAuto?.length ?? 0}` : ''}
        </span>
      </div>
      {!last ? (
        <div className="muted small">Ещё не синхронизировалось.</div>
      ) : (
        <>
          <div className="small">
            {last.ok ? <Chip tone="ok">ок</Chip> : <Chip tone="fail">ошибка</Chip>} {syncTime(last.at)}, {SYNC_TRIGGER[last.trigger] ?? last.trigger}
            {last.ok && <span className="muted"> · у Bothub {last.upstream}, у провайдера {last.total}</span>}
          </div>
          {last.error && <div className="cpx-err small">{last.error} — список не менялся</div>}
          {last.added.length > 0 && <div className="small cpx-mono">+ {last.added.join(', ')}</div>}
          {last.removed.length > 0 && <div className="small cpx-mono">− {last.removed.join(', ')}</div>}
          {last.overLimit.length > 0 && (
            <details className="small">
              <summary className="muted">Не поместились в лимит: {last.overLimit.length}</summary>
              <div className="cpx-mono">{last.overLimit.join(', ')}</div>
            </details>
          )}
          {(s.rejected?.length ?? 0) > 0 && (
            <details className="small">
              <summary className="muted">Удалены владельцем — больше не добавляются: {s.rejected!.length}</summary>
              <div className="cpx-mono">{s.rejected!.join(', ')}</div>
            </details>
          )}
          {last.staleManual.length > 0 && (
            <details className="small">
              <summary className="muted">Ручные, устаревшие по правилу: {last.staleManual.length} (удалить можно вручную)</summary>
              <div className="cpx-mono">{last.staleManual.join(', ')}</div>
            </details>
          )}
          {last.images && <ImageSyncBlock images={last.images} rejected={s.imageRejected ?? []} />}
        </>
      )}
      <div>
        <button
          type="button"
          className="btn small"
          disabled={busy !== null}
          onClick={() => void sync()}
        >
          {busy ? 'Синхронизирую…' : 'Синхронизировать сейчас'}
        </button>
      </div>
      <Msg msg={msg} />
    </div>
  );
}

/** Модели изображений в отчёте сверки: было, стало, + и −. */
function ImageSyncBlock({ images: im, rejected }: { images: ImageSync; rejected: string[] }) {
  return (
    <div className="small">
      <div>
        <b>Изображения</b>{' '}
        <span className="muted">
          · у Bothub {im.upstream}, было {im.before.length}, стало {im.total} (не больше {im.limit})
        </span>
      </div>
      {im.error && <div className="cpx-err">{im.error} — модели изображений не менялись</div>}
      {im.added.length > 0 && <div className="cpx-mono">+ {im.added.join(', ')}</div>}
      {im.removed.length > 0 && <div className="cpx-mono">− {im.removed.join(', ')}</div>}
      {(im.flagged?.length ?? 0) > 0 && <div className="cpx-mono">флаг image возвращён: {im.flagged!.join(', ')}</div>}
      {im.overLimit.length > 0 && (
        <details>
          <summary className="muted">Не поместились в лимит: {im.overLimit.length}</summary>
          <div className="cpx-mono">{im.overLimit.join(', ')}</div>
        </details>
      )}
      {rejected.length > 0 && (
        <details>
          <summary className="muted">Удалены владельцем — больше не добавляются: {rejected.length}</summary>
          <div className="cpx-mono">{rejected.join(', ')}</div>
        </details>
      )}
      {im.models.length > 0 && (
        <details>
          <summary className="muted">Модели изображений у провайдера: {im.models.length}</summary>
          <div className="cpx-mono">{im.models.join(', ')}</div>
        </details>
      )}
    </div>
  );
}
