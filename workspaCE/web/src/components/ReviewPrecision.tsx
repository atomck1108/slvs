import { useApi } from '../api.ts';
import { t, tMap } from '../i18n/index.ts';

/**
 * Точность независимого ревью (`board/qa.rs`): отказы по делу (агент поправил то, что назвал ревьюер),
 * ложные тревоги (правок нет или мимо, влили поверх) и пропуски (ревью прошло, а потом упала проверка
 * или слияние откатили). По проекту и по моделям ревьюера.
 */

export interface Precision {
  key: string;
  reviews: number;
  passes: number;
  rejections: number;
  valid: number;
  falseAlarms: number;
  pending: number;
  misses: number;
  validRate: number | null;
  falseRate: number | null;
}

interface ReviewRec {
  t: number;
  task: string;
  number: number;
  model: string;
  outcome: string;
  problems: string[];
  note: string;
  miss?: string;
}

export interface PrecisionInfo {
  days: number;
  hint: string | null;
  enough: boolean;
  project: Precision;
  models: Precision[];
  recent: ReviewRec[];
}

const pct = (v: number | null) => (v === null ? '—' : `${Math.round(v * 100)}%`);

const OUTCOME: Record<string, string> = tMap({ valid: 'stats.review.outcome.valid', falseAlarm: 'stats.review.outcome.falseAlarm', pending: 'stats.review.outcome.pending', pass: 'stats.review.outcome.pass' });
const MISS: Record<string, string> = tMap({ check: 'stats.review.miss.check', revert: 'stats.review.miss.revert' });

/** Строка у режима ревью в «Проверка перед слиянием». */
export function ReviewPrecisionHint({ projectId }: { projectId: string }) {
  const { data } = useApi<PrecisionInfo>(`/api/p/${encodeURIComponent(projectId)}/board/qa/precision?days=90`);
  if (!data || data.project.reviews === 0) return <p className="small muted qa-hint">{t('stats.review.noData')}</p>;
  const p = data.project;
  return (
    <p className="small qa-hint">
      {t('stats.review.summary', { days: data.days, reviews: p.reviews, rejections: p.rejections, valid: pct(p.validRate), falseRate: pct(p.falseRate) })}
      {p.misses > 0 ? t('stats.review.misses', { n: p.misses }) : ''}.{data.hint ? <b> {data.hint[0].toUpperCase() + data.hint.slice(1)}.</b> : !data.enough && <span className="muted"> {t('stats.review.adviceFrom')}</span>}
    </p>
  );
}

/** Раздел страницы «Статистика доски». */
export function ReviewPrecisionSection({ projectId, days }: { projectId: string; days: number }) {
  const { data } = useApi<PrecisionInfo>(`/api/p/${encodeURIComponent(projectId)}/board/qa/precision?days=${Math.max(days, 30)}`);
  if (!data || data.project.reviews === 0) return null;
  const rows = [data.project, ...data.models];
  return (
    <>
      <h3 className="mx-h">{t('stats.review.title')}</h3>
      <div className="mx-scroll">
        <table className="mx-table small">
          <thead>
            <tr>
              <th>{t('stats.review.col.reviewer')}</th>
              <th>{t('stats.review.col.reviews')}</th>
              <th>{t('stats.review.col.rejections')}</th>
              <th title={t('stats.review.col.validTip')}>{t('stats.review.col.valid')}</th>
              <th title={t('stats.review.col.falseTip')}>{t('stats.review.col.false')}</th>
              <th title={t('stats.review.col.missTip')}>{t('stats.review.col.miss')}</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((m, i) => (
              <tr key={`${i}:${m.key}`}>
                <td className="mx-model">{i === 0 ? <b>{t('stats.review.wholeProject')}</b> : m.key}</td>
                <td>{m.reviews}</td>
                <td>
                  {m.rejections}
                  {m.pending > 0 ? <span className="muted"> ({t('stats.review.waiting', { n: m.pending })})</span> : null}
                </td>
                <td>{pct(m.validRate)}</td>
                <td>{pct(m.falseRate)}</td>
                <td>{m.misses}</td>
              </tr>
            ))}
          </tbody>
        </table>
        <p className="muted small">{t('stats.review.note', { days: data.days })}</p>
      </div>
      {data.recent.length > 0 && (
        <details>
          <summary className="small muted">{t('stats.review.recent', { n: data.recent.length })}</summary>
          <ul className="small qa-recent">
            {data.recent.map((r, i) => (
              <li key={i}>
                {r.number ? `#${r.number} ` : ''}
                <b>{r.miss ? t('stats.review.missLabel', { what: MISS[r.miss] ?? r.miss }) : (OUTCOME[r.outcome] ?? r.outcome)}</b> · {r.model}
                {r.problems[0] ? ` — ${r.problems[0]}` : ''}
                {r.note ? <span className="muted"> ({r.note})</span> : null}
              </li>
            ))}
          </ul>
        </details>
      )}
    </>
  );
}
