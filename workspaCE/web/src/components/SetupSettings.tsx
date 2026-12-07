import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { setupBannerText, toolLine, type SetupRun, type SetupStatus } from '../setupText.ts';
import { Icon } from './Icon.tsx';

/**
 * «Настройки» → «Программы»: мастер первого запуска. Показывает Git, Node.js, Claude Code и CLIProxyAPI;
 * на Windows ставит недостающее одной кнопкой (`POST /api/setup/install`, `desk-server/src/tools_setup.rs`).
 */
export function SetupSettings() {
  const [tick, setTick] = useState(0);
  const { data, error } = useApi<SetupStatus>('/api/setup', tick);
  const [run, setRun] = useState<SetupRun | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const running = (run ?? data?.run)?.running ?? false;

  // Пока идёт установка — опрашиваем журнал раз в 2 с.
  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => setTick((t) => t + 1), 2000);
    return () => window.clearInterval(id);
  }, [running]);
  useEffect(() => {
    if (data) setRun(data.run);
  }, [data]);

  if (!data) {
    return (
      <section className="card">
        <div className="card-title">Программы</div>
        <p className="muted small">{error ? `Недоступно: ${error}` : 'Проверяю, что установлено…'}</p>
      </section>
    );
  }

  const install = async () => {
    setNote(null);
    try {
      setRun(await api<SetupRun>('/api/setup/install', { method: 'POST' }));
      setTick((t) => t + 1);
    } catch (e) {
      setNote(errorText(e));
    }
  };
  const r = run ?? data.run;

  return (
    <section className="card">
      <div className="card-title">Программы</div>
      <p className="muted small">
        {data.canInstall
          ? 'Что нужно панели. Недостающее ставится одной кнопкой, без прав администратора.'
          : 'Что нужно панели. На Linux и macOS недостающее ставят install-linux.sh и install-macos.sh.'}
      </p>
      <table className="small">
        <tbody>
          {data.tools.map((t) => (
            <tr key={t.key}>
              <td>{t.found ? '✓' : '✗'}</td>
              <td>
                <b>{t.label}</b>
              </td>
              <td className={t.found ? '' : 'muted'}>{toolLine(t)}</td>
              <td className="muted">{t.hint}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="row">
        {data.canInstall && (
          <button
            type="button"
            className="btn small"
            disabled={running}
            onClick={install}
          >
            {running ? 'Ставлю…' : data.missing.length ? 'Поставить недостающее' : 'Проверить и починить'}
          </button>
        )}
        <button
          type="button"
          className="btn small ghost"
          disabled={running}
          onClick={() => setTick((t) => t + 1)}
        >
          Проверить ещё раз
        </button>
      </div>
      {note && <p className="error small">{note}</p>}
      {r.lines.length > 0 && <pre className="small">{r.lines.join('\n')}</pre>}
      {r.finished && r.ok === false && <p className="error small">Не всё встало — подробности выше и в журнале setup.log.</p>}
    </section>
  );
}

/** Плашка над страницей: на Windows чего-то не хватает — ссылка на мастер. */
export function SetupBanner() {
  const { data } = useApi<SetupStatus>('/api/setup');
  const [hidden, setHidden] = useState(false);
  const text = setupBannerText(data ?? null);
  if (!text || hidden) return null;
  return (
    <div
      className="update-banner failed"
      role="alert"
    >
      <Icon name="alert" />
      <div className="update-row">
        <span>{text}</span>
        <a
          className="btn small"
          href="#/p/_setup/settings"
        >
          Поставить
        </a>
        <button
          type="button"
          className="btn small ghost"
          onClick={() => setHidden(true)}
        >
          Скрыть
        </button>
      </div>
    </div>
  );
}
