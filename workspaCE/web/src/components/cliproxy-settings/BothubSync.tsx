import { useState } from 'react';
import { api, useApi } from '../../api.ts';
import { dateFormat, t, tMap } from '../../i18n/index.ts';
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

const SYNC_TRIGGER = tMap({ start: 'integrations.bothubSync.trigger.start', schedule: 'integrations.bothubSync.trigger.schedule', manual: 'integrations.bothubSync.trigger.manual' });

function syncTime(at: string): string {
  const d = new Date(at);
  return Number.isNaN(d.getTime()) ? at : dateFormat({ day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }).format(d);
}

/** Автодобавление свежих моделей Bothub (`cliproxy_admin/bothub_sync.rs`): последняя сверка и кнопка. */
export function BothubSync({ tick, onSynced }: { tick: number; onSynced: () => void }) {
  const [ver, setVer] = useState(0);
  const data = useApi<SyncState>('/api/cliproxy/bothub-sync', tick + ver);
  const { busy, msg, run } = useAction(() => {
    setVer((x) => x + 1);
    onSynced();
  });
  const s = data.data;
  if (!s) return null;
  const last = s.last;
  const sync = () =>
    run('sync', async () => {
      const r = await api<SyncReport>('/api/cliproxy/admin/bothub-sync', { json: {} });
      if (!r.ok) throw new Error(r.error ?? t('integrations.bothubSync.failed'));
      const ia = r.images?.added.length ?? 0;
      const ir = r.images?.removed.length ?? 0;
      const chat = r.added.length || r.removed.length ? t('integrations.bothubSync.chatChanges', { added: r.added.length, removed: r.removed.length }) : '';
      const img = ia || ir ? t('integrations.bothubSync.imgChanges', { added: ia, removed: ir }) : '';
      return [chat, img].filter(Boolean).join('; ') || t('integrations.bothubSync.noChanges');
    });
  return (
    <div className="cpx-sync">
      <div className="small">
        <b>{t('integrations.bothubSync.title')}</b>{' '}
        <span className="muted">
          {t('integrations.bothubSync.summary', { limit: s.limit, hours: s.everyHours, added: s.auto.length })}
          {s.imageLimit ? t('integrations.bothubSync.summaryImages', { limit: s.imageLimit, added: s.imageAuto?.length ?? 0 }) : ''}
        </span>
      </div>
      {!last ? (
        <div className="muted small">{t('integrations.bothubSync.never')}</div>
      ) : (
        <>
          <div className="small">
            {last.ok ? <Chip tone="ok">{t('integrations.bothubSync.ok')}</Chip> : <Chip tone="fail">{t('common.error')}</Chip>} {syncTime(last.at)}, {(SYNC_TRIGGER as Record<string, string>)[last.trigger] ?? last.trigger}
            {last.ok && <span className="muted"> {t('integrations.bothubSync.counts', { upstream: last.upstream, total: last.total })}</span>}
          </div>
          {last.error && <div className="cpx-err small">{t('integrations.bothubSync.listUnchanged', { error: last.error })}</div>}
          {last.added.length > 0 && <div className="small cpx-mono">+ {last.added.join(', ')}</div>}
          {last.removed.length > 0 && <div className="small cpx-mono">− {last.removed.join(', ')}</div>}
          {last.overLimit.length > 0 && (
            <details className="small">
              <summary className="muted">{t('integrations.bothubSync.overLimit', { n: last.overLimit.length })}</summary>
              <div className="cpx-mono">{last.overLimit.join(', ')}</div>
            </details>
          )}
          {(s.rejected?.length ?? 0) > 0 && (
            <details className="small">
              <summary className="muted">{t('integrations.bothubSync.rejected', { n: s.rejected!.length })}</summary>
              <div className="cpx-mono">{s.rejected!.join(', ')}</div>
            </details>
          )}
          {last.staleManual.length > 0 && (
            <details className="small">
              <summary className="muted">{t('integrations.bothubSync.staleManual', { n: last.staleManual.length })}</summary>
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
          {busy ? t('integrations.bothubSync.syncing') : t('integrations.bothubSync.syncNow')}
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
        <b>{t('integrations.bothubSync.images')}</b>{' '}
        <span className="muted">
          {t('integrations.bothubSync.imgCounts', { upstream: im.upstream, before: im.before.length, total: im.total, limit: im.limit })}
        </span>
      </div>
      {im.error && <div className="cpx-err">{t('integrations.bothubSync.imgUnchanged', { error: im.error })}</div>}
      {im.added.length > 0 && <div className="cpx-mono">+ {im.added.join(', ')}</div>}
      {im.removed.length > 0 && <div className="cpx-mono">− {im.removed.join(', ')}</div>}
      {(im.flagged?.length ?? 0) > 0 && <div className="cpx-mono">{t('integrations.bothubSync.flagRestored', { models: im.flagged!.join(', ') })}</div>}
      {im.overLimit.length > 0 && (
        <details>
          <summary className="muted">{t('integrations.bothubSync.overLimit', { n: im.overLimit.length })}</summary>
          <div className="cpx-mono">{im.overLimit.join(', ')}</div>
        </details>
      )}
      {rejected.length > 0 && (
        <details>
          <summary className="muted">{t('integrations.bothubSync.rejected', { n: rejected.length })}</summary>
          <div className="cpx-mono">{rejected.join(', ')}</div>
        </details>
      )}
      {im.models.length > 0 && (
        <details>
          <summary className="muted">{t('integrations.bothubSync.imgModels', { n: im.models.length })}</summary>
          <div className="cpx-mono">{im.models.join(', ')}</div>
        </details>
      )}
    </div>
  );
}
