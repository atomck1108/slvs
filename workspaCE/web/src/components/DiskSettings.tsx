import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { cleanSummary, diskSize, lowBannerText, settingsPatch, type DiskCleanReport, type DiskSettingsData, type DiskStatus, type DiskUsage } from '../diskText.ts';
import { dateTime } from '../format.ts';
import { fmtNumber, t, useLang, type Key } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';
import './DiskSettings.css';

/**
 * «Настройки» → «Место на диске»: сколько занимают кэш сборок панели и журналы, потолки, «Очистить сейчас».
 * Кэши yarn/uv и `target` репозиториев — только размер и команда: панель их не удаляет.
 * Только Rust-сервер (`desk-server/src/disk.rs`).
 */

type Draft = Record<keyof DiskSettingsData, string>;

const toDraft = (s: DiskSettingsData): Draft => ({
  buildCacheMaxGb: String(s.buildCacheMaxGb),
  logKeepDays: String(s.logKeepDays),
  logMaxMb: String(s.logMaxMb),
  minFreeGb: String(s.minFreeGb),
});

const FIELDS: { key: keyof DiskSettingsData; label: Key; unit: Key; hint: Key }[] = [
  { key: 'buildCacheMaxGb', label: 'settings.disk.f.cache', unit: 'settings.disk.gb', hint: 'settings.disk.f.cacheHint' },
  { key: 'logKeepDays', label: 'settings.disk.f.keep', unit: 'settings.disk.days', hint: 'settings.disk.f.keepHint' },
  { key: 'logMaxMb', label: 'settings.disk.f.max', unit: 'settings.disk.mb', hint: 'settings.disk.f.maxHint' },
  { key: 'minFreeGb', label: 'settings.disk.f.free', unit: 'settings.disk.gb', hint: 'settings.disk.f.freeHint' },
];

export function DiskSettings({ eventTick = 0 }: { eventTick?: number }) {
  useLang();
  const [refresh, setRefresh] = useState(0);
  const { data, error } = useApi<DiskUsage>(`/api/disk${refresh ? '?refresh=1' : ''}`, refresh + eventTick);
  const [usage, setUsage] = useState<DiskUsage | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const u = usage ?? data;

  useEffect(() => {
    if (data) setUsage(data);
  }, [data]);
  useEffect(() => {
    if (u && !draft) setDraft(toDraft(u.settings));
  }, [u, draft]);

  if (!u || !draft) {
    return (
      <section className="card">
        <div className="card-title">{t('settings.disk.title')}</div>
        <p className="muted small">{error ? t('settings.disk.unavailable', { error }) : t('settings.disk.counting')}</p>
      </section>
    );
  }

  const dirty = JSON.stringify(draft) !== JSON.stringify(toDraft(u.settings));
  const save = async () => {
    setBusy(true);
    setNote(null);
    try {
      const next = await api<DiskUsage>('/api/disk/settings', { method: 'POST', json: settingsPatch(draft) });
      setUsage(next);
      setDraft(toDraft(next.settings));
      setNote(t('settings.disk.savedCleaned'));
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const clean = async () => {
    setBusy(true);
    setNote(null);
    try {
      const r = await api<{ report: DiskCleanReport; usage: DiskUsage }>('/api/disk/clean', { method: 'POST', json: {} });
      setUsage(r.usage);
      setNote(cleanSummary(r.report));
    } catch (e) {
      setNote(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const copy = (cmd: string) => {
    void navigator.clipboard?.writeText(cmd).then(() => setCopied(cmd));
  };
  const c = u.cache;
  const capGb = u.settings.buildCacheMaxGb;

  return (
    <>
      <section className="card disk-card">
        <div className="card-title">
          {t('settings.disk.title')}
          <span className={`chip tiny ${u.low ? 'bad' : 'ok'}`}>{t('settings.disk.free', { size: diskSize(u.free) })}</span>
        </div>
        {u.low && (
          <div className="banner disk-low">
            {t('settings.disk.low', { size: diskSize(u.settings.minFreeGb * 1024 ** 3) })}
          </div>
        )}
        <p className="muted small">
          {t('settings.disk.storage')} <code>{u.dataDir}</code>. {t('settings.disk.neverDeleted')}
        </p>
        <table className="disk-table">
          <tbody>
            <tr>
              <th>{t('settings.disk.buildCache')}</th>
              <td>
                <b>{diskSize(c.total)}</b>
                <span className="muted"> {capGb > 0 ? t('settings.disk.ofCap', { cap: `${fmtNumber(capGb)} ${t('settings.disk.gb')}` }) : t('settings.disk.noCap')}</span>
              </td>
            </tr>
            <tr className="sub">
              <th>{t('settings.disk.bases')}</th>
              <td>{diskSize(c.base)}</td>
            </tr>
            <tr className="sub">
              <th>{t('settings.disk.active')}</th>
              <td>{diskSize(c.active)}</td>
            </tr>
            <tr className="sub">
              <th>{t('settings.disk.other')}</th>
              <td>{diskSize(c.other)}</td>
            </tr>
            <tr>
              <th>{t('settings.disk.logs')}</th>
              <td>
                <b>{diskSize(u.logs)}</b>
                <span className="muted"> · {t('settings.disk.files', { n: u.logFiles })}</span>
              </td>
            </tr>
          </tbody>
        </table>
        <div className="settings-inline">
          <button
            type="button"
            className="btn small primary"
            disabled={busy}
            onClick={() => void clean()}
          >
            <Icon name="trash" /> {t('settings.disk.cleanNow')}
          </button>
          <button
            type="button"
            className="btn small ghost"
            disabled={busy}
            onClick={() => setRefresh((x) => x + 1)}
          >
            <Icon name="refresh" /> {t('settings.disk.recount')}
          </button>
          {note && <span className="small">{note}</span>}
        </div>
        {u.lastClean && (
          <p className="muted small">
            {t('settings.disk.lastClean', { at: dateTime(u.lastClean.at), summary: cleanSummary(u.lastClean) })}
            {u.lastClean.cache.over ? `. ${t('settings.disk.capUnreachable')}` : ''}.
          </p>
        )}

        <h3 className="small">{t('settings.disk.ceilings')}</h3>
        <div className="disk-fields">
          {FIELDS.map((f) => (
            <label
              key={f.key}
              className="field"
              title={t(f.hint)}
            >
              <span>
                {t(f.label)}, {t(f.unit)} <span className="muted">({t('settings.disk.byDefault', { value: u.defaults[f.key] })})</span>
              </span>
              <input
                inputMode="decimal"
                value={draft[f.key]}
                onChange={(e) => setDraft({ ...draft, [f.key]: e.target.value })}
              />
            </label>
          ))}
        </div>
        <div className="settings-inline">
          <button
            type="button"
            className="btn small primary"
            disabled={busy || !dirty}
            onClick={() => void save()}
          >
            {t('common.save')}
          </button>
          {dirty && (
            <button
              type="button"
              className="btn small ghost"
              disabled={busy}
              onClick={() => setDraft(toDraft(u.settings))}
            >
              {t('common.cancel')}
            </button>
          )}
        </div>
      </section>

      <section className="card disk-card">
        <div className="card-title">{t('settings.disk.external')}</div>
        <p className="muted small">{t('settings.disk.externalHint')}</p>
        {u.external.length === 0 ? (
          <p className="muted small">{t('settings.disk.notFound')}</p>
        ) : (
          <table className="disk-table">
            <tbody>
              {u.external.map((e) => (
                <tr key={e.path}>
                  <th title={e.path}>{e.name}</th>
                  <td>
                    <b>{diskSize(e.bytes)}</b>
                  </td>
                  <td className="disk-cmd">
                    <code>{e.command}</code>
                    <button
                      type="button"
                      className="icon-btn"
                      title={t('settings.disk.copyCmd')}
                      onClick={() => copy(e.command)}
                    >
                      <Icon name={copied === e.command ? 'check' : 'copy'} />
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>
    </>
  );
}

/** Плашка «мало места» под верхней панелью; ведёт в «Настройки» → «Место на диске». */
export function DiskBanner({ eventTick }: { eventTick: number }) {
  useLang();
  const { data } = useApi<DiskStatus>('/api/disk/status', eventTick);
  const [hidden, setHidden] = useState<number | null>(null);
  const text = lowBannerText(data ?? null);
  if (!text || hidden === eventTick) return null;
  return (
    <div
      className="update-banner failed disk-banner"
      role="alert"
    >
      <Icon name="alert" />
      <div className="update-row">
        <span>{text}</span>
        <a
          className="btn small"
          href="#/p/_disk/settings"
        >
          {t('settings.disk.title')}
        </a>
        <button
          type="button"
          className="btn small ghost"
          onClick={() => setHidden(eventTick)}
        >
          {t('settings.disk.hide')}
        </button>
      </div>
    </div>
  );
}
