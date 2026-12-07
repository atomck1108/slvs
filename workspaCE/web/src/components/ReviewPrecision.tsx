import { useApi } from '../api.ts';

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

const OUTCOME: Record<string, string> = { valid: 'по делу', falseAlarm: 'ложная тревога', pending: 'ждёт исхода', pass: 'прошло' };
const MISS: Record<string, string> = { check: 'потом упала проверка', revert: 'слияние откатили' };

/** Строка у режима ревью в «Проверка перед слиянием». */
export function ReviewPrecisionHint({ projectId }: { projectId: string }) {
  const { data } = useApi<PrecisionInfo>(`/api/p/${encodeURIComponent(projectId)}/board/qa/precision?days=90`);
  if (!data || data.project.reviews === 0) return <p className="small muted qa-hint">Точность ревью: данных пока нет — копится с ревью.</p>;
  const p = data.project;
  return (
    <p className="small qa-hint">
      Точность ревью за {data.days} д: ревью {p.reviews}, отказов {p.rejections} — по делу {pct(p.validRate)}, ложных тревог {pct(p.falseRate)}
      {p.misses > 0 ? `, пропусков ${p.misses}` : ''}.{data.hint ? <b> {data.hint[0].toUpperCase() + data.hint.slice(1)}.</b> : !data.enough && <span className="muted"> Совет — с 10 ревью.</span>}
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
      <h3 className="mx-h">Точность независимого ревью</h3>
      <div className="mx-scroll">
        <table className="mx-table small">
          <thead>
            <tr>
              <th>Ревьюер</th>
              <th>Ревью</th>
              <th>Отказов</th>
              <th title="Агент поправил то, что назвал ревьюер">По делу</th>
              <th title="Правок нет или мимо замечаний, влили поверх">Ложные</th>
              <th title="Ревью прошло, а потом упала проверка или слияние откатили">Пропуски</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((m, i) => (
              <tr key={`${i}:${m.key}`}>
                <td className="mx-model">{i === 0 ? <b>весь проект</b> : m.key}</td>
                <td>{m.reviews}</td>
                <td>
                  {m.rejections}
                  {m.pending > 0 ? <span className="muted"> ({m.pending} ждут)</span> : null}
                </td>
                <td>{pct(m.validRate)}</td>
                <td>{pct(m.falseRate)}</td>
                <td>{m.misses}</td>
              </tr>
            ))}
          </tbody>
        </table>
        <p className="muted small">За {data.days} д. Доли — от отказов, исход которых уже ясен (следующее ревью или слияние).</p>
      </div>
      {data.recent.length > 0 && (
        <details>
          <summary className="small muted">Последние отказы и пропуски ({data.recent.length})</summary>
          <ul className="small qa-recent">
            {data.recent.map((r, i) => (
              <li key={i}>
                {r.number ? `#${r.number} ` : ''}
                <b>{r.miss ? `пропуск: ${MISS[r.miss] ?? r.miss}` : (OUTCOME[r.outcome] ?? r.outcome)}</b> · {r.model}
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
