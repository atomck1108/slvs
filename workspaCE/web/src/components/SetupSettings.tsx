import { useEffect, useState } from 'react';
import { api, errorText, useApi } from '../api.ts';
import { setupBanner, toolLine, type SetupRun, type SetupStatus, type SetupTool } from '../setupText.ts';
import { Icon } from './Icon.tsx';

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
export function SetupSettings() {
  const [tick, setTick] = useState(0);
  const { data, error } = useApi<SetupStatus>('/api/setup', tick);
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
        Что нужно панели. Недостающее ставится кнопкой, без прав администратора; чего мастер на этой системе не
        ставит — подсказка рядом.
      </p>
      <table className="small">
        <tbody>
          <ToolRows tools={data.tools.filter((t) => !t.optional)} />
        </tbody>
      </table>
      {data.login && <p className="small">{data.login}</p>}
      {data.tools.some((t) => t.optional) && (
        <>
          <p className="muted small">Необязательно — для отдельных возможностей:</p>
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
          {banner.canInstall ? 'Поставить' : 'Подробнее'}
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
