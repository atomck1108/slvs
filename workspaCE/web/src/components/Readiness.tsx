import type { Readiness } from '../../../shared/types.ts';
import { STEP_SYMBOL } from '../format.ts';

/** Узкая полоска из сегментов для списка задач. */
export function ReadinessBar({ readiness }: { readiness: Readiness }) {
  return (
    <div
      className="rbar"
      title={readiness.steps.map((s) => `${s.label}: ${STEP_SYMBOL[s.state]}`).join('\n')}
    >
      {readiness.steps.map((s) => (
        <span
          key={s.key}
          className={`rbar-seg ${s.state}`}
        />
      ))}
    </div>
  );
}

/** Шаги готовности с подписями и пояснением источника. */
export function ReadinessSteps({ readiness }: { readiness: Readiness }) {
  return (
    <ol className="rsteps">
      {readiness.steps.map((s, i) => (
        <li
          key={s.key}
          className={`rstep ${s.state}`}
          title={s.detail}
        >
          <span className="rstep-dot">{s.state === 'done' ? '✓' : s.state === 'skip' ? '–' : i + 1}</span>
          <span className="rstep-label">{s.label}</span>
          <span className="rstep-detail">{s.detail || STEP_SYMBOL[s.state]}</span>
        </li>
      ))}
    </ol>
  );
}
