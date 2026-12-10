import type { ScannerStatus, SecurityVerdict } from '../../../../shared/types.ts';
import { t, tMap } from '../../i18n/index.ts';

const VERDICT: Record<SecurityVerdict['status'], string> = tMap({
  running: 'integrations.verdict.running',
  safe: 'integrations.verdict.safe',
  caution: 'integrations.verdict.caution',
  high: 'integrations.verdict.high',
  unchecked: 'integrations.verdict.unchecked',
  error: 'integrations.verdict.error',
});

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
          {status.version && status.version !== status.pinned && <span className="muted"> {t('integrations.verdict.pinned', { version: status.pinned })}</span>} ·{' '}
          {t('integrations.verdict.llmStage', { model: status.llmModel ?? t('common.none').toLowerCase() })}
        </>
      ) : (
        <>
          {t('integrations.verdict.notInstalled')}{' '}
          <button
            type="button"
            className="btn ghost small"
            disabled={busy || !status.uv}
            title={status.install}
            onClick={onInstall}
          >
            {status.uv ? t('integrations.verdict.install', { version: status.pinned }) : t('integrations.verdict.needUv')}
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
      {t('integrations.verdict.check')} <b>{VERDICT[v.status]}</b>
      {v.scanner && <span className="muted"> · {v.scanner}{v.llm ? t('integrations.verdict.staticAndLlm') : ''}</span>}
      {v.note && <div className="muted">{v.note}</div>}
      {v.findings.length > 0 && (
        <ul className="mcp-findings">
          {v.findings.map((f, i) => (
            <li
              key={i}
              className={f.disagreed ? 'muted' : ''}
            >
              {f.severity} {f.rule} {f.title} {f.file && `${f.file}${f.line ? `:${f.line}` : ''}`}
              {f.disagreed && t('integrations.verdict.llmRejected')}
            </li>
          ))}
        </ul>
      )}
      {v.report && <div className="muted">{t('integrations.verdict.report', { report: v.report })}</div>}
    </div>
  );
}
