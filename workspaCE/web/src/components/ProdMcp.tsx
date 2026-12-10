import { useEffect, useRef, useState } from 'react';
import type { ProdMcpProbe, ProdMcpProbeResult, ProdMcpState, ProdMcpStatus } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { t, tMap } from '../i18n/index.ts';

const STATE_LABEL: Record<ProdMcpState, string> = tMap({
  imported: 'integrations.prodMcp.state.imported',
  configured: 'integrations.prodMcp.state.configured',
  no_credentials: 'integrations.prodMcp.state.noCredentials',
  not_installed: 'integrations.prodMcp.state.notInstalled',
  unsupported: 'integrations.prodMcp.state.unsupported',
});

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
    ? t('integrations.prodMcp.titleStatus', { kinds: data.kinds.map((k) => `${k.label} — ${STATE_LABEL[k.state]}`).join('; ') })
    : t('integrations.prodMcp.titleChecking');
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
          onChanged={() => setTick((n) => n + 1)}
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
      setInfo(t('integrations.prodMcp.reread'));
      void runProbe();
    });

  const importExtra = (name: string, on: boolean) =>
    run(async () => {
      setData(await api<ProdMcpStatus>(`${base}/extra`, { method: 'POST', json: { name, on } }));
      setInfo(t(on ? 'integrations.prodMcp.imported' : 'integrations.prodMcp.notPassed', { name }));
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
      setInfo(t('integrations.prodMcp.removed', { names: r.removed.join(', '), backup: r.backup }));
    });

  return (
    <dialog
      ref={dialog}
      className="dialog mcp-dialog"
      onClose={onClose}
    >
      <h2>{t('integrations.prodMcp.heading')}</h2>
      {data?.loginShell && <p className="muted small">{data.loginShell}</p>}
      <p className="muted small">
        {t('integrations.prodMcp.intro1')} <code>--mcp-config</code>
        {t('integrations.prodMcp.intro2', { file: data?.configFile ?? t('integrations.prodMcp.panelFile') })}
      </p>
      {!data && <div className="page-loading">{t('integrations.accounts.testing')}</div>}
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
              {s.global && <span className="pill small"> {t('integrations.prodMcp.inGlobal')}</span>}
              {s.command && <div className="muted">{t('integrations.prodMcp.program', { command: s.command })}</div>}
              <ProbeLine
                result={probeOf(s.name)}
                probing={probing}
              />
              {cliOf(s.name).map((c) => (
                <div
                  key={c.session}
                  className={c.status === 'connected' ? 'muted' : ''}
                >
                  {t('integrations.prodMcp.cliInSession', { session: c.session, status: c.status })}
                </div>
              ))}
              {s.added.length > 0 && <div className="muted">{t('integrations.prodMcp.addedReadOnly', { names: s.added.join(', ') })}</div>}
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
              {t('integrations.prodMcp.fillIn')} <code>{data.envFile}</code>: {k.missing.join(', ')}
            </div>
          )}
          {k.install && (
            <div className="small muted">
              {t('integrations.prodMcp.install')} <code>{k.install}</code>
            </div>
          )}
        </div>
      ))}
      {data?.offered && data.offered.length > 0 && (
        <div className="mcp-kind">
          <div className="mcp-kind-head">
            <b>{t('integrations.prodMcp.offeredTitle')}</b>
          </div>
          <div className="small muted">{t('integrations.prodMcp.offeredHint')}</div>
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
                {t('integrations.prodMcp.import')}
              </button>
            </div>
          ))}
        </div>
      )}
      {data?.sources && data.sources.length > 0 && (
        <details className="small muted">
          <summary>{t('integrations.prodMcp.sources', { n: data.sources.length })}</summary>
          {data.sources.map((f) => (
            <div key={f}>
              <code>{f}</code>
            </div>
          ))}
        </details>
      )}
      {data && data.global.length > 0 && (
        <div className="banner">
          {data.global.join(', ')} {t('integrations.prodMcp.global1')} <code>~/.claude.json</code>
          {t('integrations.prodMcp.global2')} <code>~/.claude.json.bak-…</code>
          {t('integrations.prodMcp.global3')}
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
            {t('integrations.prodMcp.removeGlobal')}
          </button>
        )}
        {confirm && (
          <button
            type="button"
            className="btn danger"
            disabled={busy}
            onClick={() => void removeGlobal()}
          >
            {t('integrations.prodMcp.confirmRemove', { names: data?.global.join(', ') ?? '' })}
          </button>
        )}
        <button
          type="button"
          className="btn ghost"
          disabled={busy || probing}
          onClick={() => void runProbe()}
        >
          {probing ? t('integrations.prodMcp.probing') : t('integrations.prodMcp.probe')}
        </button>
        <button
          type="button"
          className="btn ghost"
          disabled={busy}
          onClick={() => void reimport()}
        >
          {t('integrations.prodMcp.importFrom')}
        </button>
        <button
          type="button"
          className="btn primary"
          onClick={() => dialog.current?.close()}
        >
          {t('common.done')}
        </button>
      </div>
    </dialog>
  );
}

/** Итог запуска сервера: ответил на initialize или упал (код выхода и хвост stderr без секретов). */
function ProbeLine({ result, probing }: { result: ProdMcpProbeResult | undefined; probing: boolean }) {
  if (!result) return probing ? <div className="muted">{t('integrations.prodMcp.probingStart')}</div> : null;
  if (result.ok) {
    return (
      <div className="muted">
        <span className="source ok">
          <span className="source-dot" />
        </span>{' '}
        {t('integrations.prodMcp.starts', { server: result.server ?? t('integrations.prodMcp.replied') })}
        {result.tools != null && t('integrations.prodMcp.toolsCount', { n: result.tools })} · {t('integrations.prodMcp.ms', { ms: result.ms })}
      </div>
    );
  }
  return (
    <div>
      <span className="source bad">
        <span className="source-dot" />
      </span>{' '}
      {t('integrations.prodMcp.failsToStart', { error: result.error ?? '' })}
      {result.stderr && <pre className="mcp-stderr small">{result.stderr}</pre>}
    </div>
  );
}
