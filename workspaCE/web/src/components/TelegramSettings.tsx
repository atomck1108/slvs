import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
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
  kinds: { id: string; label: string }[];
}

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
    const t = setInterval(() => setTick((x) => x + 1), 2000);
    return () => clearInterval(t);
  }, [s?.pairing, s?.paired]);

  if (!s || !draft) {
    return (
      <section className="card">
        <div className="card-title">Telegram</div>
        <p className="muted small">{error ? `Недоступно: ${error} (нужен Rust-сервер S.L.V.S.)` : 'Загрузка…'}</p>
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
    if ((await run('/api/telegram/token', { token: value }, value ? 'Токен сохранён' : 'Токен удалён')) !== null) setToken('');
  };
  const test = async () => {
    const r = await run('/api/telegram/test', {});
    if (r)
      setNote(
        r.sent
          ? `Бот @${String((r as unknown as { bot: string }).bot)} отвечает, тестовое сообщение отправлено`
          : 'Бот отвечает; привяжите чат, чтобы получить сообщение',
      );
    setTick((x) => x + 1);
  };
  const dirty = JSON.stringify(draft) !== JSON.stringify(s.settings);
  const setKind = (id: string, on: boolean) => setDraft({ ...draft, kinds: { ...draft.kinds, [id]: on } });

  return (
    <>
      <section className="card telegram-card">
        <div className="card-title">
          Telegram
          <span className={`chip tiny ${s.paired && s.connected ? 'ok' : s.tokenSet ? 'warn' : 'bad'}`}>
            {!s.tokenSet ? 'не настроен' : !s.paired ? 'не привязан' : s.connected ? 'работает' : 'нет связи'}
          </span>
        </div>
        <p className="muted small">
          Карточки «Ждут решения» приходят в вашего бота: разрешения, «Нужны решения», правила, бюджет, отчёт за сутки. Отвечать — кнопками или ответом (reply)
          на сообщение; решение то же, что в панели, в истории — «в Telegram». Входящих подключений не нужно: панель сама опрашивает Telegram.
        </p>
        <p className="muted small">
          Кураторы проектов пишут сюда сами — важные итоги и вопросы, с именем проекта в начале. Ответьте реплаем на сообщение куратора: текст, фото или файл
          придут в его чат с пометкой «из Telegram», а ответ куратора вернётся реплаем.
        </p>

        <h3 className="small">1. Бот</h3>
        <p className="muted small">
          Создайте бота у{' '}
          <a
            href="https://t.me/BotFather"
            target="_blank"
            rel="noreferrer"
          >
            @BotFather
          </a>{' '}
          (команда <code>/newbot</code>) и вставьте токен.
        </p>
        <label className="field">
          <span>
            Токен бота: <b>{s.tokenSet ? 'задан' : 'не задан'}</b>
            {s.bot ? ` · @${s.bot}` : ''}
          </span>
          <input
            type="password"
            autoComplete="off"
            placeholder={s.tokenSet ? 'новый токен — заменить' : '123456789:AA…'}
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
            Сохранить
          </button>
          {s.tokenSet && (
            <button
              type="button"
              className="btn small ghost"
              disabled={busy}
              onClick={() => confirm('Удалить токен? Бот перестанет присылать карточки.') && void saveToken('')}
            >
              Удалить
            </button>
          )}
        </div>

        <h3 className="small">2. Привязка</h3>
        {s.paired ? (
          <div className="settings-inline">
            <span className="small">
              Привязан: <b>{s.paired.name ?? 'владелец'}</b>
              {s.paired.at ? ` · с ${new Date(s.paired.at).toLocaleString()}` : ''}. Сообщения от других людей бот не принимает
              {s.ignored ? ` (пропущено: ${s.ignored})` : ''}.
            </span>
            <button
              type="button"
              className="btn small ghost"
              disabled={busy}
              onClick={() => void run('/api/telegram/unpair', {}, 'Отвязано')}
            >
              Отвязать
            </button>
          </div>
        ) : s.pairing ? (
          <div className="telegram-pair">
            <p className="small">
              Отправьте боту{' '}
              {s.pairing.link ? (
                <a
                  href={s.pairing.link}
                  target="_blank"
                  rel="noreferrer"
                >
                  @{s.bot}
                </a>
              ) : (
                'вашему боту'
              )}{' '}
              сообщение:
            </p>
            <code className="telegram-code">{s.pairing.command}</code>
            <p className="muted small">Код одноразовый, действует 10 минут. Привязывается тот, кто первым отправит код.</p>
          </div>
        ) : (
          <div className="settings-inline">
            <span className="muted small">Чат не привязан.</span>
            <button
              type="button"
              className="btn small primary"
              disabled={busy || !s.tokenSet}
              onClick={() => void run('/api/telegram/pair', {})}
            >
              Привязать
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
            Проверить
          </button>
          {note && <span className="small muted">{note}</span>}
        </div>
        {s.lastError && <div className="banner warn small">Последняя ошибка: {s.lastError}</div>}
      </section>

      <section className="card">
        <div className="card-title">Что присылать</div>
        <div className="telegram-kinds">
          {s.kinds.map((k) => (
            <label
              key={k.id}
              className="settings-toggle small"
            >
              <input
                type="checkbox"
                checked={draft.kinds[k.id] !== false}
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
          Разрешать опасные действия из Telegram (со вторым нажатием «Точно разрешить?»). Выключено — только «Отклонить», разрешить — в панели.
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
          Тихие часы: сообщения приходят без звука
        </label>
        {draft.quiet && (
          <div className="settings-inline telegram-quiet">
            <>
              <input
                type="time"
                aria-label="С"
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
                aria-label="До"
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
          <span>Адрес панели для ссылок</span>
          <input
            type="url"
            placeholder="https://мой-пк.ts.net:4318 (пусто — без ссылки)"
            value={draft.panelUrl}
            onChange={(e) => setDraft({ ...draft, panelUrl: e.target.value })}
          />
        </label>
        <div className="settings-inline">
          <button
            type="button"
            className="btn small primary"
            disabled={busy || !dirty}
            onClick={() => void run('/api/telegram/settings', draft, 'Сохранено · действует сразу')}
          >
            Сохранить
          </button>
        </div>
      </section>
    </>
  );
}
