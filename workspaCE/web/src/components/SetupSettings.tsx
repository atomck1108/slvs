import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { setupBanner, toolLine, type SetupRun, type SetupStatus, type SetupTool } from '../setupText.ts';
import { Icon } from './Icon.tsx';
import { t } from '../i18n/index.ts';

/** Опрос раз в 2 с, пока идёт установка. */
function usePollWhileRunning(running: boolean, setTick: (f: (t: number) => number) => void) {
  useEffect(() => {
    if (!running) return;
    const id = window.setInterval(() => setTick((t) => t + 1), 2000);
    return () => window.clearInterval(id);
  }, [running, setTick]);
}

function ToolRows({ tools }: { tools: SetupTool[] }) {
  return (
    <>
      {tools.map((t) => (
        <tr key={t.key}>
          <td>{t.found ? '✓' : t.optional ? '–' : '✗'}</td>
          <td>
            <b>{t.label}</b>
          </td>
          <td className={t.found ? '' : 'muted'}>{toolLine(t)}</td>
          <td className="muted">{t.hint}</td>
        </tr>
      ))}
    </>
  );
}

/**
 * «Настройки» → «Программы»: мастер первого запуска. Обязательное (Git, Claude Code, CLIProxyAPI, на Windows
 * и Node.js) ставит одной кнопкой там, где умеет (`POST /api/setup/install`, `desk-server/src/tools_setup.rs`);
 * остальное и необязательное (gh, uv, Node.js на Linux/macOS) — подсказкой.
 */
export function SetupSettings({ onStatus }: { onStatus?: (s: SetupStatus) => void } = {}) {
  const [tick, setTick] = useState(0);
  const { data, error } = useApi<SetupStatus>('/api/setup', tick);
  // Мастер первого запуска следит, всё ли обязательное на месте.
  useEffect(() => {
    if (data) onStatus?.(data);
  }, [data, onStatus]);
  const [run, setRun] = useState<SetupRun | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const running = (run ?? data?.run)?.running ?? false;

  // Пока идёт установка — опрашиваем журнал раз в 2 с.
  usePollWhileRunning(running, setTick);
  useEffect(() => {
    if (data) setRun(data.run);
  }, [data]);

  if (!data) {
    return (
      <section className="card">
        <div className="card-title">{t('setup.settings.title')}</div>
        <p className="muted small">{error ? t('setup.settings.unavailable', { error }) : t('setup.settings.checking')}</p>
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
      <div className="card-title">{t('setup.settings.title')}</div>
      <p className="muted small">{t('setup.settings.lead')}</p>
      <table className="small">
        <tbody>
          <ToolRows tools={data.tools.filter((t) => !t.optional)} />
        </tbody>
      </table>
      {data.login && <p className="small">{data.login}</p>}
      {data.tools.some((t) => t.optional) && (
        <>
          <p className="muted small">{t('setup.settings.optional')}</p>
          <table className="small">
            <tbody>
              <ToolRows tools={data.tools.filter((t) => t.optional)} />
            </tbody>
          </table>
        </>
      )}
      <div className="row">
        {data.canInstall && (
          <button
            type="button"
            className="btn small"
            disabled={running}
            onClick={install}
          >
            {running ? t('setup.settings.installing') : data.missing.length ? t('setup.settings.installMissing') : t('setup.settings.checkFix')}
          </button>
        )}
        <button
          type="button"
          className="btn small ghost"
          disabled={running}
          onClick={() => setTick((t) => t + 1)}
        >
          {t('setup.settings.recheck')}
        </button>
      </div>
      {note && <p className="error small">{note}</p>}
      {r.lines.length > 0 && <pre className="small">{r.lines.join('\n')}</pre>}
      {r.finished && r.ok === false && <p className="error small">{t('setup.settings.failed')}</p>}
    </section>
  );
}

/** Плашка над страницей: не хватает обязательного (на любой ОС) или идёт установка — ссылка на мастер. */
export function SetupBanner() {
  const [tick, setTick] = useState(0);
  const { data } = useApi<SetupStatus>('/api/setup', tick);
  const [hidden, setHidden] = useState(false);
  const banner = setupBanner(data ?? null);
  usePollWhileRunning(banner?.running ?? false, setTick);
  if (!banner || hidden) return null;
  return (
    <div
      className={banner.running ? 'update-banner' : 'update-banner failed'}
      role={banner.running ? 'status' : 'alert'}
    >
      <Icon name={banner.running ? 'download' : 'alert'} />
      <div className="update-row">
        <span>{banner.text}</span>
        <a
          className="btn small"
          href="#/p/_setup/settings"
        >
          {banner.canInstall ? t('setup.settings.install') : t('setup.settings.details')}
        </a>
        <button
          type="button"
          className="btn small ghost"
          onClick={() => setHidden(true)}
        >
          {t('common.hide')}
        </button>
      </div>
    </div>
  );
}
