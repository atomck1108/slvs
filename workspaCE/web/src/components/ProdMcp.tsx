import { useEffect, useRef, useState } from 'react';
import type { ProdMcpProbe, ProdMcpProbeResult, ProdMcpState, ProdMcpStatus } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';

const STATE_LABEL: Record<ProdMcpState, string> = {
  imported: 'импортирован',
  configured: 'настроен',
  no_credentials: 'нет учётных данных',
  not_installed: 'не установлен',
  unsupported: 'не поддерживается',
};

function ready(state: ProdMcpState): boolean {
  return state === 'imported' || state === 'configured';
}

/**
 * Точка «MCP» в шапке проекта с MCP прода: ClickHouse, Postgres, Grafana и прочее из Cursor/Claude (только сессиям проекта).
 * По клику — подробности, проверка запуска каждого сервера, «Импортировать» и «Убрать из общего конфига Claude».
 */
export function ProdMcpDot({ projectId }: { projectId: string }) {
  const [tick, setTick] = useState(0);
  const base = `/api/p/${projectId}/prod-mcp`;
  const status = useApi<ProdMcpStatus>(base, tick);
  const [open, setOpen] = useState(false);
  const data = status.data;
  // MCP прода у проекта не включён (или сервер старый) — точки нет.
  if (!data && status.error) return null;
  // Готов хоть один сервер — зелёный; ни одного — «не подключено» (серым, не красным).
  const ok = data ? data.kinds.some((k) => ready(k.state)) : undefined;
  const title = data
    ? `MCP прода: ${data.kinds.map((k) => `${k.label} — ${STATE_LABEL[k.state]}`).join('; ')}`
    : 'MCP прода: проверяю…';
  return (
    <>
      <button
        type="button"
        className={`source source-btn ${ok === undefined ? 'unknown' : ok ? 'ok' : 'off'}`}
        title={title}
        onClick={() => setOpen(true)}
      >
        <span className="source-dot" />
        <span className="hide-md">MCP</span>
      </button>
      {open && (
        <ProdMcpDialog
          base={base}
          status={data}
          onChanged={() => setTick((t) => t + 1)}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

export function ProdMcpDialog({
  base,
  status,
  onChanged,
  onClose,
}: {
  base: string;
  status: ProdMcpStatus | null;
  onChanged: () => void;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [data, setData] = useState(status);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [probe, setProbe] = useState<ProdMcpProbe | null>(null);
  const [probing, setProbing] = useState(false);

  const runProbe = async () => {
    setProbing(true);
    try {
      const p = await api<ProdMcpProbe>(`${base}/probe`, { method: 'POST' });
      setProbe(p);
      setData(p.status);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setProbing(false);
    }
  };

  useEffect(() => {
    dialog.current?.showModal();
    // Сразу проверить, запускаются ли серверы: так видно, почему «MCP сломан».
    void runProbe();
  }, []);
  useEffect(() => setData(status), [status]);

  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setInfo(null);
    try {
      await fn();
      onChanged();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const reimport = () =>
    run(async () => {
      setData(await api<ProdMcpStatus>(`${base}/import`, { method: 'POST' }));
      setInfo('Настройки Cursor, Claude, файл учётных данных MCP прода и входная оболочка перечитаны.');
      void runProbe();
    });

  const importExtra = (name: string, on: boolean) =>
    run(async () => {
      setData(await api<ProdMcpStatus>(`${base}/extra`, { method: 'POST', json: { name, on } }));
      setInfo(on ? `${name} импортирован для проекта.` : `${name} больше не передаётся проекту.`);
    });

  const probeOf = (name: string): ProdMcpProbeResult | undefined => probe?.results.find((r) => r.name === name);
  const cliOf = (name: string) => probe?.cli.filter((c) => c.name === name) ?? [];

  const removeGlobal = () =>
    run(async () => {
      const r = await api<{ removed: string[]; backup: string; status: ProdMcpStatus }>(`${base}/remove-global`, {
        method: 'POST',
      });
      setData(r.status);
      setConfirm(false);
      setInfo(`Убраны из общего конфига: ${r.removed.join(', ')}. Копия: ${r.backup}`);
    });

  return (
    <dialog
      ref={dialog}
      className="dialog mcp-dialog"
      onClose={onClose}
    >
      <h2>MCP прода: только чтение</h2>
      {data?.loginShell && <p className="muted small">{data.loginShell}</p>}
      <p className="muted small">
        Эти серверы получают только сессии этого проекта (через <code>--mcp-config</code>). Чтение идёт без карточки разрешения,
        остальное спрашивает. Секреты лежат в {data?.configFile ?? 'файле панели'} (0600) и здесь не показываются.
      </p>
      {!data && <div className="page-loading">Проверяю…</div>}
      {data?.kinds.map((k) => (
        <div
          key={k.kind}
          className="mcp-kind"
        >
          <div className="mcp-kind-head">
            <span className={`source ${ready(k.state) ? 'ok' : 'bad'}`}>
              <span className="source-dot" />
              <b>{k.label}</b>
            </span>
            <span className="muted small">{STATE_LABEL[k.state]}</span>
          </div>
          <div className="small">{k.message}</div>
          {k.servers.map((s) => (
            <div
              key={s.name}
              className="mcp-server small"
            >
              <code>{s.name}</code> · {s.flavor} · {s.transport} · {s.source}
              {s.global && <span className="pill small"> в общем конфиге — виден всем проектам</span>}
              {s.command && <div className="muted">Программа: {s.command}</div>}
              <ProbeLine
                result={probeOf(s.name)}
                probing={probing}
              />
              {cliOf(s.name).map((c) => (
                <div
                  key={c.session}
                  className={c.status === 'connected' ? 'muted' : ''}
                >
                  CLI в сессии «{c.session}»: {c.status}
                </div>
              ))}
              {s.added.length > 0 && <div className="muted">Добавлено для «только чтения»: {s.added.join(', ')}</div>}
              {s.notes.map((n) => (
                <div
                  key={n}
                  className="muted"
                >
                  {n}
                </div>
              ))}
            </div>
          ))}
          {k.missing.length > 0 && (
            <div className="small muted">
              Заполните в <code>{data.envFile}</code>: {k.missing.join(', ')}
            </div>
          )}
          {k.install && (
            <div className="small muted">
              Установка: <code>{k.install}</code>
            </div>
          )}
        </div>
      ))}
      {data?.offered && data.offered.length > 0 && (
        <div className="mcp-kind">
          <div className="mcp-kind-head">
            <b>Ещё в общих настройках Cursor / Claude Desktop</b>
          </div>
          <div className="small muted">Не похожи на серверы прода, поэтому не переданы. Нужен сервер в сессиях проекта — импортируйте.</div>
          {data.offered.map((o) => (
            <div
              key={o.name}
              className="mcp-server small"
            >
              <code>{o.name}</code> · {o.transport} · {o.source}{' '}
              <button
                type="button"
                className="btn ghost small"
                disabled={busy}
                onClick={() => void importExtra(o.name, true)}
              >
                Импортировать
              </button>
            </div>
          ))}
        </div>
      )}
      {data?.sources && data.sources.length > 0 && (
        <details className="small muted">
          <summary>Прочитанные файлы настроек ({data.sources.length})</summary>
          {data.sources.map((f) => (
            <div key={f}>
              <code>{f}</code>
            </div>
          ))}
        </details>
      )}
      {data && data.global.length > 0 && (
        <div className="banner">
          {data.global.join(', ')} — ещё в общих mcpServers <code>~/.claude.json</code>: их видят все проекты, не только
          этот проект. «Убрать из общего конфига Claude» перенесёт их только в проект (с копией{' '}
          <code>~/.claude.json.bak-…</code>). Другие программы, которые читают общий конфиг, их потеряют.
        </div>
      )}
      {data?.error && <div className="banner error">{data.error}</div>}
      {error && <div className="banner error">{error}</div>}
      {info && <div className="banner">{info}</div>}
      <div className="dialog-actions">
        {data && data.global.length > 0 && !confirm && (
          <button
            type="button"
            className="btn ghost"
            disabled={busy}
            onClick={() => setConfirm(true)}
          >
            Убрать из общего конфига Claude
          </button>
        )}
        {confirm && (
          <button
            type="button"
            className="btn danger"
            disabled={busy}
            onClick={() => void removeGlobal()}
          >
            Да, убрать {data?.global.join(', ')}
          </button>
        )}
        <button
          type="button"
          className="btn ghost"
          disabled={busy || probing}
          onClick={() => void runProbe()}
        >
          {probing ? 'Проверяю серверы…' : 'Проверить серверы'}
        </button>
        <button
          type="button"
          className="btn ghost"
          disabled={busy}
          onClick={() => void reimport()}
        >
          Импортировать из Cursor и Claude
        </button>
        <button
          type="button"
          className="btn primary"
          onClick={() => dialog.current?.close()}
        >
          Готово
        </button>
      </div>
    </dialog>
  );
}

/** Итог запуска сервера: ответил на initialize или упал (код выхода и хвост stderr без секретов). */
function ProbeLine({ result, probing }: { result: ProdMcpProbeResult | undefined; probing: boolean }) {
  if (!result) return probing ? <div className="muted">Проверяю запуск…</div> : null;
  if (result.ok) {
    return (
      <div className="muted">
        <span className="source ok">
          <span className="source-dot" />
        </span>{' '}
        Запускается: {result.server ?? 'ответил'}
        {result.tools != null && ` · инструментов: ${result.tools}`} · {result.ms} мс
      </div>
    );
  }
  return (
    <div>
      <span className="source bad">
        <span className="source-dot" />
      </span>{' '}
      Не запускается: {result.error}
      {result.stderr && <pre className="mcp-stderr small">{result.stderr}</pre>}
    </div>
  );
}
