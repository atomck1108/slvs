import type { ScannerStatus, SecurityVerdict } from '../../../../shared/types.ts';

const VERDICT: Record<SecurityVerdict['status'], string> = {
  running: 'проверка идёт…',
  safe: 'SAFE',
  caution: 'CAUTION',
  high: 'HIGH — блокирует',
  unchecked: 'не проверено',
  error: 'сканер не запустился',
};

export function ScannerLine({ status, busy, onInstall }: { status: ScannerStatus | null; busy: boolean; onInstall: () => void }) {
  if (!status) return null;
  return (
    <div className="small">
      <span className={`source ${status.installed ? 'ok' : 'bad'}`}>
        <span className="source-dot" />
      </span>{' '}
      {status.installed ? (
        <>
          SkillSpector {status.version ?? '?'}
          {status.version && status.version !== status.pinned && <span className="muted"> (панель ставит {status.pinned})</span>} ·{' '}
          LLM-этап: {status.llmModel ?? 'нет'} через CLIProxy
        </>
      ) : (
        <>
          SkillSpector не установлен — без него добавить можно только с причиной.{' '}
          <button
            type="button"
            className="btn ghost small"
            disabled={busy || !status.uv}
            title={status.install}
            onClick={onInstall}
          >
            {status.uv ? `Установить ${status.pinned}` : 'Нужен uv'}
          </button>
          <div className="muted">
            <code>{status.install}</code>
          </div>
        </>
      )}
    </div>
  );
}

export function VerdictView({ v }: { v: SecurityVerdict | null }) {
  if (!v) return null;
  const tone = v.status === 'safe' ? 'ok' : v.status === 'running' ? 'unknown' : 'bad';
  return (
    <div>
      <span className={`source ${tone}`}>
        <span className="source-dot" />
      </span>{' '}
      Проверка: <b>{VERDICT[v.status]}</b>
      {v.scanner && <span className="muted"> · {v.scanner}{v.llm ? ' (статика и LLM)' : ''}</span>}
      {v.note && <div className="muted">{v.note}</div>}
      {v.findings.length > 0 && (
        <ul className="mcp-findings">
          {v.findings.map((f, i) => (
            <li
              key={i}
              className={f.disagreed ? 'muted' : ''}
            >
              {f.severity} {f.rule} {f.title} {f.file && `${f.file}${f.line ? `:${f.line}` : ''}`}
              {f.disagreed && ' — LLM-этап отклонил'}
            </li>
          ))}
        </ul>
      )}
      {v.report && <div className="muted">Отчёт: {v.report}</div>}
    </div>
  );
}
