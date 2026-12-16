import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { dateFormat, t } from '../i18n/index.ts';
import './TelegramSettings.css';

/**
 * «Настройки» → Telegram: бот для карточек «Ждут решения» и сообщений кураторов. Токен — только «задан / не задан»
 * (хранится в панели, наружу не отдаётся), привязка кодом `/start <код>`, какие карточки слать,
 * тихие часы и опасные действия. Только Rust-сервер (`desk-server/src/telegram/`).
 */

export interface TelegramSettingsData {
  kinds: Record<string, boolean>;
  quiet: { from: string; to: string } | null;
  danger: 'confirm' | 'off';
  panelUrl: string;
  /** Карточка уходит, если не решена за столько минут (0 — сразу). */
  delayMin: number;
  /** Не слать, пока владелец в панели. */
  holdWhenPresent: boolean;
}

export interface TelegramStatus {
  tokenSet: boolean;
  bot: string | null;
  connected: boolean;
  lastError: string | null;
  ignored: number;
  paired: { name: string | null; at: string | null } | null;
  pairing: {
    code: string;
    command: string;
    link: string | null;
    expiresAt: string | null;
  } | null;
  open: number;
  settings: TelegramSettingsData;
  /** `default` — включён ли вид, пока владелец его не переключал. */
  kinds: { id: string; label: string; default: boolean }[];
  /** Отправки за сутки по видам: `card`, `report`, `curator`, `reply`, `update`. */
  sentDay: Record<string, number>;
}

const SENT_KINDS = ['card', 'report', 'curator', 'reply', 'update'] as const;

export function TelegramSettings() {
  const [tick, setTick] = useState(0);
  const { data, error } = useApi<TelegramStatus>('/api/telegram', tick);
  const [status, setStatus] = useState<TelegramStatus | null>(null);
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [draft, setDraft] = useState<TelegramSettingsData | null>(null);
  const s = status ?? data;

  useEffect(() => {
    if (data) setStatus(data);
  }, [data]);
  useEffect(() => {
    if (s && !draft) setDraft(s.settings);
  }, [s, draft]);
  // Пока ждём /start — следим за привязкой.
  useEffect(() => {
    if (!s?.pairing || s.paired) return;
    const timer = setInterval(() => setTick((x) => x + 1), 2000);
    return () => clearInterval(timer);
  }, [s?.pairing, s?.paired]);

  if (!s || !draft) {
    return (
      <section className="card">
        <div className="card-title">Telegram</div>
        <p className="muted small">{error ? t('integrations.external.unavailable', { error }) : t('common.loading')}</p>
      </section>
    );
  }

  const run = async (url: string, json: unknown, done?: string) => {
    setBusy(true);
    setNote(null);
    try {
      const next = await api<TelegramStatus & { sent?: boolean }>(url, {
        method: 'POST',
        json,
      });
      if ('tokenSet' in next) setStatus(next);
      setNote(done ?? null);
      return next;
    } catch (e) {
      setNote(errorText(e));
      return null;
    } finally {
      setBusy(false);
    }
  };

  const saveToken = async (value: string) => {
    if ((await run('/api/telegram/token', { token: value }, value ? t('integrations.telegram.tokenSaved') : t('integrations.telegram.tokenRemoved'))) !== null) setToken('');
  };
  const test = async () => {
    const r = await run('/api/telegram/test', {});
    if (r)
      setNote(
        r.sent
          ? t('integrations.telegram.testSent', { bot: String((r as unknown as { bot: string }).bot) })
          : t('integrations.telegram.testNoChat'),
      );
    setTick((x) => x + 1);
  };
  const dirty = JSON.stringify(draft) !== JSON.stringify(s.settings);
  const sent = SENT_KINDS.filter((k) => (s.sentDay?.[k] ?? 0) > 0).map((k) => `${t(`integrations.telegram.sent.${k}`)} ${s.sentDay[k]}`);
  const sentLine = s.paired ? t('integrations.telegram.sentDay', { list: sent.length ? sent.join(', ') : t('integrations.telegram.sentNone') }) : null;
  const setKind = (id: string, on: boolean) => setDraft({ ...draft, kinds: { ...draft.kinds, [id]: on } });

  return (
    <>
      <section className="card telegram-card">
        <div className="card-title">
          Telegram
          <span className={`chip tiny ${s.paired && s.connected ? 'ok' : s.tokenSet ? 'warn' : 'bad'}`}>
            {!s.tokenSet ? t('integrations.telegram.notConfigured') : !s.paired ? t('integrations.telegram.notPaired') : s.connected ? t('integrations.status.running') : t('integrations.telegram.noConnection')}
          </span>
        </div>
        <p className="muted small">
          {t('integrations.telegram.intro1')}
        </p>
        <p className="muted small">
          {t('integrations.telegram.intro2')}
        </p>

        <h3 className="small">{t('integrations.telegram.step1')}</h3>
        <p className="muted small">
          {t('integrations.telegram.createBot')}{' '}
          <a
            href="https://t.me/BotFather"
            target="_blank"
            rel="noreferrer"
          >
            @BotFather
          </a>{' '}
          {t('integrations.telegram.commandPre')} <code>/newbot</code>{t('integrations.telegram.commandPost')}
        </p>
        <label className="field">
          <span>
            {t('integrations.telegram.tokenLabel')} <b>{s.tokenSet ? t('integrations.keys.set') : t('integrations.keys.notSet')}</b>
            {s.bot ? ` · @${s.bot}` : ''}
          </span>
          <input
            type="password"
            autoComplete="off"
            placeholder={s.tokenSet ? t('integrations.telegram.newToken') : '123456789:AA…'}
            value={token}
            onChange={(e) => setToken(e.target.value)}
          />
        </label>
        <div className="settings-inline">
          <button
            type="button"
            className="btn small primary"
            disabled={busy || !token.trim()}
            onClick={() => void saveToken(token)}
          >
            {t('common.save')}
          </button>
          {s.tokenSet && (
            <button
              type="button"
              className="btn small ghost"
              disabled={busy}
              onClick={() => confirm(t('integrations.telegram.confirmRemove')) && void saveToken('')}
            >
              {t('common.delete')}
            </button>
          )}
        </div>

        <h3 className="small">{t('integrations.telegram.step2')}</h3>
        {s.paired ? (
          <div className="settings-inline">
            <span className="small">
              {t('integrations.telegram.paired')} <b>{s.paired.name ?? t('integrations.telegram.owner')}</b>
              {s.paired.at ? t('integrations.telegram.since', { when: dateFormat({ dateStyle: 'medium', timeStyle: 'short' }).format(new Date(s.paired.at)) }) : ''}. {t('integrations.telegram.othersIgnored')}
              {s.ignored ? t('integrations.telegram.skipped', { n: s.ignored }) : ''}.
            </span>
            <button
              type="button"
              className="btn small ghost"
              disabled={busy}
              onClick={() => void run('/api/telegram/unpair', {}, t('integrations.telegram.unpaired'))}
            >
              {t('integrations.telegram.unpair')}
            </button>
          </div>
        ) : s.pairing ? (
          <div className="telegram-pair">
            <p className="small">
              {t('integrations.telegram.sendToBot')}{' '}
              {s.pairing.link ? (
                <a
                  href={s.pairing.link}
                  target="_blank"
                  rel="noreferrer"
                >
                  @{s.bot}
                </a>
              ) : (
                t('integrations.telegram.yourBot')
              )}{' '}
              {t('integrations.telegram.message')}
            </p>
            <code className="telegram-code">{s.pairing.command}</code>
            <p className="muted small">{t('integrations.telegram.codeNote')}</p>
          </div>
        ) : (
          <div className="settings-inline">
            <span className="muted small">{t('integrations.telegram.noChat')}</span>
            <button
              type="button"
              className="btn small primary"
              disabled={busy || !s.tokenSet}
              onClick={() => void run('/api/telegram/pair', {})}
            >
              {t('integrations.telegram.pair')}
            </button>
          </div>
        )}
        <div className="settings-inline">
          <button
            type="button"
            className="btn small"
            disabled={busy || !s.tokenSet}
            onClick={() => void test()}
          >
            {t('integrations.accounts.test')}
          </button>
          {note && <span className="small muted">{note}</span>}
        </div>
        {sentLine && <p className="muted small">{sentLine}</p>}
        {s.lastError && <div className="banner warn small">{t('integrations.telegram.lastError', { error: s.lastError })}</div>}
      </section>

      <section className="card">
        <div className="card-title">{t('integrations.telegram.whatToSend')}</div>
        <div className="telegram-kinds">
          {s.kinds.map((k) => (
            <label
              key={k.id}
              className="settings-toggle small"
            >
              <input
                type="checkbox"
                checked={draft.kinds[k.id] ?? k.default}
                onChange={(e) => setKind(k.id, e.target.checked)}
              />
              {k.label}
            </label>
          ))}
        </div>
        <label className="settings-toggle small">
          <input
            type="checkbox"
            checked={draft.danger === 'confirm'}
            onChange={(e) =>
              setDraft({
                ...draft,
                danger: e.target.checked ? 'confirm' : 'off',
              })
            }
          />
          {t('integrations.telegram.danger')}
        </label>
        <label className="settings-toggle small">
          <input
            type="checkbox"
            checked={draft.quiet !== null}
            onChange={(e) =>
              setDraft({
                ...draft,
                quiet: e.target.checked ? { from: '23:00', to: '08:00' } : null,
              })
            }
          />
          {t('integrations.telegram.quiet')}
        </label>
        <label className="settings-toggle small">
          <input
            type="checkbox"
            checked={draft.holdWhenPresent}
            onChange={(e) => setDraft({ ...draft, holdWhenPresent: e.target.checked })}
          />
          {t('integrations.telegram.holdWhenPresent')}
        </label>
        <label className="field">
          <span>{t('integrations.telegram.delay')}</span>
          <input
            type="number"
            min={0}
            max={120}
            value={draft.delayMin}
            onChange={(e) => setDraft({ ...draft, delayMin: Math.max(0, Math.min(120, Math.round(Number(e.target.value) || 0))) })}
          />
        </label>
        {draft.quiet && (
          <div className="settings-inline telegram-quiet">
            <>
              <input
                type="time"
                aria-label={t('integrations.telegram.from')}
                value={draft.quiet.from}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    quiet: { ...draft.quiet!, from: e.target.value },
                  })
                }
              />
              <span className="small">—</span>
              <input
                type="time"
                aria-label={t('integrations.telegram.to')}
                value={draft.quiet.to}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    quiet: { ...draft.quiet!, to: e.target.value },
                  })
                }
              />
            </>
          </div>
        )}
        <label className="field">
          <span>{t('integrations.telegram.panelUrl')}</span>
          <input
            type="url"
            placeholder={t('integrations.telegram.panelUrlPlaceholder')}
            value={draft.panelUrl}
            onChange={(e) => setDraft({ ...draft, panelUrl: e.target.value })}
          />
        </label>
        <div className="settings-inline">
          <button
            type="button"
            className="btn small primary"
            disabled={busy || !dirty}
            onClick={() => void run('/api/telegram/settings', draft, t('integrations.tokens.savedNow'))}
          >
            {t('common.save')}
          </button>
        </div>
      </section>
    </>
  );
}
