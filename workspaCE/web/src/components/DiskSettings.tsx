import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { cleanSummary, diskSize, lowBannerText, settingsPatch, type DiskCleanReport, type DiskSettingsData, type DiskStatus, type DiskUsage } from '../diskText.ts';
import { dateTime } from '../format.ts';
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

const FIELDS: { key: keyof DiskSettingsData; label: string; unit: string; hint: string }[] = [
  { key: 'buildCacheMaxGb', label: 'Потолок кэша сборок', unit: 'ГБ', hint: 'копии target для worktree задач; сверх него уходят копии завершённых и старых задач' },
  { key: 'logKeepDays', label: 'Журналы: хранить', unit: 'дней', hint: 'desk-*.log, журналы сессий, update-*.log, cliproxy.log' },
  { key: 'logMaxMb', label: 'Журналы: всего не больше', unit: 'МБ', hint: 'сверх — удаляются самые старые' },
  { key: 'minFreeGb', label: 'Порог свободного места', unit: 'ГБ', hint: 'ниже — предупреждение и авточистка' },
];

export function DiskSettings({ eventTick = 0 }: { eventTick?: number }) {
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
        <div className="card-title">Место на диске</div>
        <p className="muted small">{error ? `Недоступно: ${error} (нужен Rust-сервер S.L.V.S.)` : 'Считаю место…'}</p>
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
      setNote('Сохранено, чистка по новым потолкам выполнена');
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
          Место на диске
          <span className={`chip tiny ${u.low ? 'bad' : 'ok'}`}>свободно {diskSize(u.free)}</span>
        </div>
        {u.low && (
          <div className="banner disk-low">
            Свободного места меньше порога ({diskSize(u.settings.minFreeGb * 1024 ** 3)}): панель сама чистит кэш сборок и журналы. Если этого мало —
            посмотрите кэши вне панели ниже.
          </div>
        )}
        <p className="muted small">
          Хранилище панели: <code>{u.dataDir}</code>. Копии задач в работе и на проверке и базы репозиториев не удаляются никогда.
        </p>
        <table className="disk-table">
          <tbody>
            <tr>
              <th>Кэш сборок панели</th>
              <td>
                <b>{diskSize(c.total)}</b>
                <span className="muted"> из {capGb > 0 ? `${String(capGb).replace('.', ',')} ГБ` : '— (потолок 0)'}</span>
              </td>
            </tr>
            <tr className="sub">
              <th>базы репозиториев</th>
              <td>{diskSize(c.base)}</td>
            </tr>
            <tr className="sub">
              <th>копии задач в работе / на проверке</th>
              <td>{diskSize(c.active)}</td>
            </tr>
            <tr className="sub">
              <th>остальные копии (уйдут при очистке)</th>
              <td>{diskSize(c.other)}</td>
            </tr>
            <tr>
              <th>Журналы</th>
              <td>
                <b>{diskSize(u.logs)}</b>
                <span className="muted"> · файлов: {u.logFiles}</span>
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
            <Icon name="trash" /> Очистить сейчас
          </button>
          <button
            type="button"
            className="btn small ghost"
            disabled={busy}
            onClick={() => setRefresh((x) => x + 1)}
          >
            <Icon name="refresh" /> Пересчитать
          </button>
          {note && <span className="small">{note}</span>}
        </div>
        {u.lastClean && (
          <p className="muted small">
            Последняя чистка {dateTime(u.lastClean.at)} — {cleanSummary(u.lastClean)}
            {u.lastClean.cache.over ? '. Потолок кэша недостижим: остались только задачи в работе и базы' : ''}.
          </p>
        )}

        <h3 className="small">Потолки</h3>
        <div className="disk-fields">
          {FIELDS.map((f) => (
            <label
              key={f.key}
              className="field"
              title={f.hint}
            >
              <span>
                {f.label}, {f.unit} <span className="muted">(по умолчанию {u.defaults[f.key]})</span>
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
            Сохранить
          </button>
          {dirty && (
            <button
              type="button"
              className="btn small ghost"
              disabled={busy}
              onClick={() => setDraft(toDraft(u.settings))}
            >
              Отменить
            </button>
          )}
        </div>
      </section>

      <section className="card disk-card">
        <div className="card-title">Кэши вне панели</div>
        <p className="muted small">Панель их только меряет и не удаляет. Чтобы освободить место — выполните команду в терминале.</p>
        {u.external.length === 0 ? (
          <p className="muted small">Не найдено.</p>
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
                      title="Скопировать команду"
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
          Место на диске
        </a>
        <button
          type="button"
          className="btn small ghost"
          onClick={() => setHidden(eventTick)}
        >
          Скрыть
        </button>
      </div>
    </div>
  );
}
