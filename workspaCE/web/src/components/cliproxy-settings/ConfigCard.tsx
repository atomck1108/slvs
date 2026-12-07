import { useEffect, useState } from 'react';
import { api, useApi } from '../../api.ts';
import { useAction, Msg } from './ui.tsx';

// ---------- конфиг ----------

interface Fields {
  host: string | null;
  port: number | null;
  authDir: string | null;
  debug: boolean | null;
  loggingToFile: boolean | null;
  requestLog: boolean | null;
  requestRetry: number | null;
  maxRetryInterval: number | null;
  proxyUrl: string | null;
  routingStrategy: string | null;
  allowRemote: boolean | null;
}
interface ConfigInfo {
  path: string | null;
  exists: boolean;
  layout?: string;
  fields?: Fields;
  strategies?: string[];
  backups?: number;
}

export function ConfigCard({ tick, onChanged }: { tick: number; onChanged: () => void }) {
  const info = useApi<ConfigInfo>('/api/cliproxy/config', tick);
  const [f, setF] = useState<Fields | null>(null);
  useEffect(() => {
    if (info.data?.fields) setF(info.data.fields);
  }, [info.data]);
  const { busy, msg, run } = useAction(onChanged);
  const c = info.data;
  if (!c) return null;
  if (!c.exists || !f || !c.fields) {
    return (
      <section className="card">
        <div className="card-title">Конфигурация</div>
        <p className="muted small">Файла конфига нет{c.path ? ` (${c.path})` : ''} — не подключено.</p>
      </section>
    );
  }
  const orig = c.fields;
  const changed = Object.fromEntries(Object.entries(f).filter(([k, v]) => v !== orig[k as keyof Fields]));
  const dirty = Object.keys(changed).length > 0;
  const set = <K extends keyof Fields>(k: K, v: Fields[K]) => setF({ ...f, [k]: v });
  const num = (v: string) => (v.trim() === '' ? null : Number(v));
  const save = (restart: boolean) =>
    run(restart ? 'restart' : 'save', async () => (await api<{ message: string }>('/api/cliproxy/admin/config', { json: { fields: changed, restart } })).message);
  return (
    <section className="card">
      <div className="card-title">Конфигурация</div>
      <p className="muted small">
        {c.path} · {c.layout === 'v8' ? 'раскладка v8' : 'старая раскладка'}. Меняются только эти значения; комментарии и прочие ключи
        остаются. Перед записью — копия (*.bak-дата{c.backups ? `, сейчас ${c.backups}` : ''}).
      </p>
      <fieldset
        className="settings-grid"
      >
        <label className="field">
          <span>Адрес (host)</span>
          <input
            value={f.host ?? ''}
            placeholder="пусто — все интерфейсы"
            onChange={(e) => set('host', e.target.value)}
          />
        </label>
        <label className="field">
          <span>Порт</span>
          <input
            inputMode="numeric"
            value={f.port ?? ''}
            onChange={(e) => set('port', num(e.target.value))}
          />
        </label>
        <label className="field">
          <span>Папка учёток (auth-dir)</span>
          <input
            value={f.authDir ?? ''}
            onChange={(e) => set('authDir', e.target.value)}
          />
        </label>
        <label className="field">
          <span>Прокси для запросов (proxy-url)</span>
          <input
            value={f.proxyUrl ?? ''}
            placeholder="socks5://… или пусто"
            onChange={(e) => set('proxyUrl', e.target.value)}
          />
        </label>
        <label className="field">
          <span>Выбор учётки (routing.strategy)</span>
          <select
            value={f.routingStrategy ?? 'round-robin'}
            onChange={(e) => set('routingStrategy', e.target.value)}
          >
            {(c.strategies ?? []).map((x) => (
              <option key={x}>{x}</option>
            ))}
          </select>
        </label>
        <label className="field">
          <span>Повторы запроса (request-retry)</span>
          <input
            inputMode="numeric"
            value={f.requestRetry ?? ''}
            onChange={(e) => set('requestRetry', num(e.target.value))}
          />
        </label>
        <label className="field">
          <span>Пауза повтора, с (max-retry-interval)</span>
          <input
            inputMode="numeric"
            value={f.maxRetryInterval ?? ''}
            onChange={(e) => set('maxRetryInterval', num(e.target.value))}
          />
        </label>
        <div className="cpx-toggles">
          {(
            [
              ['loggingToFile', 'Журнал в файл'],
              ['requestLog', 'Журнал запросов'],
              ['debug', 'Отладка'],
              ['allowRemote', 'Управление не только с localhost'],
            ] as const
          ).map(([k, label]) => (
            <label
              key={k}
              className="settings-toggle"
            >
              <input
                type="checkbox"
                checked={f[k] === true}
                onChange={(e) => set(k, e.target.checked)}
              />
              <span>{label}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <div className="cpx-actions">
        <button
          type="button"
          className="btn primary"
          disabled={!dirty || busy !== null}
          onClick={() => void save(true)}
        >
          Сохранить и перезапустить
        </button>
        <button
          type="button"
          className="btn"
          disabled={!dirty || busy !== null}
          onClick={() => void save(false)}
        >
          Только сохранить
        </button>
        {dirty && (
          <button
            type="button"
            className="btn"
            onClick={() => setF(orig)}
          >
            Отменить
          </button>
        )}
      </div>
      <Msg msg={msg} />
    </section>
  );
}
