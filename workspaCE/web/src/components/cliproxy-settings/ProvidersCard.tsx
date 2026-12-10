import { useState } from 'react';
import { api, errorText, useApi } from '../../api.ts';
import { useBothub, useDesk } from '../../desk.ts';
import { t } from '../../i18n/index.ts';
import { type ConnectResult, connectError, connectSummary } from '../../bothubConnect.ts';
import type { Provider, Quiet } from './types.ts';
import { Chip, useAction, Msg } from './ui.tsx';
import { BothubSync } from './BothubSync.tsx';

// ---------- провайдеры с API-ключами ----------

interface ProvDraft {
  name: string;
  baseUrl: string;
  prefix: string;
  apiKey: string;
  models: string;
  isNew: boolean;
}

/** Метка модели изображений в строке редактора: CLIProxy пускает её на /v1/images/*. */
const IMAGE_MARK = '[image]';
const modelsText = (p: Provider) =>
  p.models.map((m) => (m.alias ? `${m.name} = ${m.alias}` : m.name) + (m.image ? ` ${IMAGE_MARK}` : '')).join('\n');
const parseModels = (text: string) =>
  text
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => {
      const image = l.toLowerCase().endsWith(IMAGE_MARK);
      const line = image ? l.slice(0, -IMAGE_MARK.length).trim() : l;
      const [name, alias] = line.split('=').map((x) => x.trim());
      return { name, ...(alias ? { alias } : {}), image };
    });

/** «BotHub»: ключ API и кнопка «Подключить» — провайдер `bothub` в CLIProxy и его модели без правки конфига. */
export function BothubConnectCard({ tick, onChanged }: { tick: number; onChanged: () => void }) {
  const desk = useDesk();
  const connected = useBothub();
  const [key, setKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ text: string; error: boolean } | null>(null);
  const providers = useApi<Quiet & { providers?: Provider[] }>('/api/cliproxy/providers', tick);
  const models = providers.data?.providers?.find((p) => p.name === 'bothub')?.models.length ?? 0;
  // Ответ с ошибкой несёт `code` — шаг, на котором остановилось (обычный `api()` его теряет).
  const connect = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const res = await fetch('/api/cliproxy/admin/bothub-connect', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ apiKey: key.trim() }),
      });
      const data = (await res.json().catch(() => null)) as (ConnectResult & { error?: string; code?: string }) | null;
      if (!res.ok || !data) {
        setMsg({ text: connectError(data?.error ?? `HTTP ${res.status}`, data?.code), error: true });
      } else {
        setKey('');
        setMsg(connectSummary(data));
      }
      desk.reloadStatus();
      onChanged();
    } catch (e) {
      setMsg({ text: connectError(t('integrations.bothubCard.panelNoReply', { error: errorText(e) }), 'panel-unreachable'), error: true });
    } finally {
      setBusy(false);
    }
  };
  return (
    <section
      className="card"
      id="bothub-connect"
    >
      <div className="card-title">
        BotHub {connected ? <Chip tone="ok">{t('integrations.bothubCard.connected')}</Chip> : <Chip tone="off">{t('integrations.bothubCard.notConnected')}</Chip>}
      </div>
      <p className="muted small">
        {t('integrations.bothubCard.intro')}
        {connected && models > 0 ? ` ${t('integrations.bothubCard.modelsNow', { n: models })}` : ''}
      </p>
      <div className="cpx-actions">
        <input
          className="input"
          type="password"
          autoComplete="new-password"
          value={key}
          placeholder={connected ? t('integrations.bothubCard.newKey') : t('integrations.bothubCard.key')}
          onChange={(e) => setKey(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && key.trim() && !busy) void connect();
          }}
        />
        <button
          type="button"
          className="btn primary"
          disabled={busy || !key.trim()}
          onClick={() => void connect()}
        >
          {busy ? <span className="spinner small" /> : null} {connected ? t('integrations.bothubCard.updateKey') : t('integrations.bothubCard.connect')}
        </button>
      </div>
      <Msg msg={msg} />
    </section>
  );
}

export function ProvidersCard({ tick }: { tick: number }) {
  const bothub = useBothub();
  const [ver, setT] = useState(0);
  const data = useApi<Quiet & { providers?: Provider[] }>('/api/cliproxy/providers', tick + ver);
  const [edit, setEdit] = useState<ProvDraft | null>(null);
  const { busy, msg, run } = useAction(() => setT((x) => x + 1));
  const d = data.data;
  const save = () =>
    run('save', async () => {
      if (!edit) return;
      await api('/api/cliproxy/admin/providers', {
        json: { name: edit.name, baseUrl: edit.baseUrl, prefix: edit.prefix || null, apiKey: edit.apiKey || null, models: parseModels(edit.models) },
      });
      setEdit(null);
      return t('common.saved');
    });
  return (
    <section className="card">
      <div className="card-title">{t('integrations.providers.title')}</div>
      <p className="muted small">{t('integrations.providers.intro', { names: bothub ? 'BotHub, ' : '' })}</p>
      {!d ? null : !d.connected ? (
        <p className="muted small">{d.reason ?? t('integrations.accounts.notConnected')}</p>
      ) : d.error ? (
        <div className="cpx-err">{d.error}</div>
      ) : (
        <div className="cpx-list">
          {(d.providers ?? []).length === 0 && <p className="muted small">{t('common.none')}.</p>}
          {(d.providers ?? []).map((p) => (
            <div
              key={p.name}
              className="cpx-item"
            >
              <div className="cpx-item-main">
                <b>{p.name}</b> {p.disabled ? <Chip tone="off">{t('integrations.providers.disabled')}</Chip> : p.keys > 0 ? <Chip tone="ok">{t('integrations.providers.keySet')}</Chip> : <Chip tone="off">{t('integrations.providers.keyNotSet')}</Chip>}
                <div className="muted small cpx-mono">{p.baseUrl}</div>
                <div className="muted small">
                  {p.prefix ? t('integrations.providers.prefix', { prefix: p.prefix }) : ''}{t('integrations.providers.models', { n: p.models.length })}
                  {p.models.some((m) => m.image) ? t('integrations.providers.imageModels', { n: p.models.filter((m) => m.image).length }) : ''}
                </div>
                {p.name === 'bothub' && (
                  <BothubSync
                    tick={tick + ver}
                    onSynced={() => setT((x) => x + 1)}
                  />
                )}
              </div>
              <div className="cpx-item-actions">
                <button
                  type="button"
                  className="btn small"
                  onClick={() => setEdit({ name: p.name, baseUrl: p.baseUrl, prefix: p.prefix ?? '', apiKey: '', models: modelsText(p), isNew: false })}
                >
                  {t('common.edit')}
                </button>
                <button
                  type="button"
                  className="btn small danger"
                  disabled={busy !== null}
                  onClick={() => {
                    if (confirm(t('integrations.providers.confirmRemove', { name: p.name })))
                      void run(p.name, async () => void (await api(`/api/cliproxy/admin/providers/${encodeURIComponent(p.name)}`, { method: 'DELETE' })));
                  }}
                >
                  {t('common.delete')}
                </button>
              </div>
            </div>
          ))}
          {!edit && (
            <div>
              <button
                type="button"
                className="btn"
                onClick={() => setEdit({ name: '', baseUrl: 'https://', prefix: '', apiKey: '', models: '', isNew: true })}
              >
                {t('integrations.providers.add')}
              </button>
            </div>
          )}
        </div>
      )}
      {edit && (
        <div className="cpx-edit">
          <div className="settings-grid">
            <label className="field">
              <span>{t('integrations.providers.name')}</span>
              <input
                value={edit.name}
                disabled={!edit.isNew}
                onChange={(e) => setEdit({ ...edit, name: e.target.value })}
              />
            </label>
            <label className="field">
              <span>{t('integrations.providers.baseUrl')}</span>
              <input
                value={edit.baseUrl}
                onChange={(e) => setEdit({ ...edit, baseUrl: e.target.value })}
              />
            </label>
            <label className="field">
              <span>{t('integrations.providers.modelPrefix')}</span>
              <input
                value={edit.prefix}
                placeholder={t('integrations.providers.optional')}
                onChange={(e) => setEdit({ ...edit, prefix: e.target.value })}
              />
            </label>
            <label className="field">
              <span>{t('integrations.providers.apiKey')}</span>
              <input
                type="password"
                autoComplete="new-password"
                value={edit.apiKey}
                placeholder={edit.isNew ? t('integrations.providers.required') : t('integrations.providers.keepOld')}
                onChange={(e) => setEdit({ ...edit, apiKey: e.target.value })}
              />
            </label>
            <label className="field wide">
              <span>{t('integrations.providers.modelsLabel', { mark: IMAGE_MARK })}</span>
              <textarea
                className="mono"
                rows={4}
                value={edit.models}
                onChange={(e) => setEdit({ ...edit, models: e.target.value })}
              />
            </label>
          </div>
          <div className="cpx-actions">
            <button
              type="button"
              className="btn primary"
              disabled={busy !== null}
              onClick={() => void save()}
            >
              {t('common.save')}
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => setEdit(null)}
            >
              {t('common.cancel')}
            </button>
          </div>
        </div>
      )}
      <Msg msg={msg} />
    </section>
  );
}
