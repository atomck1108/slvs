import { useRef } from 'react';
import type { ProjectInfo, TaskSummary, WorkTask } from '../../../shared/types.ts';
import { applyOrder, nextOrder, type Frozen } from '../nextOrder.ts';
import { workCounts } from '../workCounts.ts';
import { STAGE_LABEL } from '../format.ts';
import { Icon } from '../components/Icon.tsx';
import { ReadinessBar } from '../components/Readiness.tsx';
import { workTaskRefLabel } from '../components/WorkTaskList.tsx';
import { workHref } from './route.ts';
import { t } from '../i18n/index.ts';

export function WorkOverview({ project, tasks }: { project: ProjectInfo; tasks: WorkTask[] | null }) {
  if (!tasks) return <div className="page-loading">{t('setup.overview.loadingProject')}</div>;
  const counts = workCounts(tasks);
  const { blocked, active } = counts;
  const rows = [...blocked, ...active];
  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>{t('setup.overview.title', { name: project.name })}</h1>
          <p className="muted">
            {t('setup.overview.stats', { blocked: blocked.length, active: active.length, fresh: counts.fresh.length })}
            {counts.notes ? t('setup.overview.notes', { n: counts.notes }) : ''}
          </p>
        </div>
        {project.features.board && (
          <a
            className="btn"
            href={`#/p/${project.id}/board`}
          >
            <Icon name="terminal" /> {t('setup.overview.board')}
          </a>
        )}
      </header>
      <div className="next-list">
        {rows.map((t) => (
          <a
            key={t.key}
            className="next-row card"
            href={workHref(project.id, t.key)}
          >
            <div className="next-main">
              <div className="next-top">
                <span className="trow-id">{workTaskRefLabel(t)}</span>
                <span className={`pill small stage-${t.stage}`}>{t.statusLabel}</span>
              </div>
              <div className="next-title">{t.title}</div>
              <div className="next-action">
                <Icon
                  name="arrowRight"
                  size={14}
                />
                {t.readiness.next}
              </div>
            </div>
            <div className="next-side">
              <span className="next-pct">{t.readiness.percent}%</span>
              <ReadinessBar readiness={t.readiness} />
            </div>
          </a>
        ))}
        {rows.length === 0 && <div className="empty-small">{t('setup.overview.noActive')}</div>}
      </div>
    </div>
  );
}

/** Порядок «Что дальше» по последней работе агента: считается при заходе на страницу (монтаж) и
 *  не чаще раза в несколько минут, чтобы строки не прыгали на каждое обновление. */
function useFrozenOrder(list: TaskSummary[]): TaskSummary[] {
  const frozen = useRef<Frozen | null>(null);
  frozen.current = nextOrder(list, frozen.current, Date.now());
  return applyOrder(list, frozen.current);
}

/** Сводка, пока задача не выбрана: что делать дальше по активным задачам. */
export function Overview({ project, tasks }: { project: string; tasks: TaskSummary[] | null }) {
  const active = useFrozenOrder(tasks?.filter((t) => t.stage !== 'done' && t.stage !== 'new' && t.readiness.next) ?? []);
  if (!tasks) return <div className="page-loading">{t('setup.overview.loadingAll')}</div>;
  const fresh = tasks.filter((t) => t.stage === 'new');
  const dirty = tasks.filter((t) => t.branches.some((b) => b.dirty > 0));
  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>{t('setup.overview.titleAll')}</h1>
          <p className="muted">
            {t('setup.overview.statsAll', { active: active.length, fresh: fresh.length, dirty: dirty.length })}
          </p>
        </div>
      </header>
      <div className="next-list">
        {active.map((t) => (
          <a
            key={t.id}
            className="next-row card"
            href={`#/p/${project}/tasks/${t.id}`}
          >
            <div className="next-main">
              <div className="next-top">
                <span className="trow-id">#{t.id}</span>
                <span className={`pill small stage-${t.stage}`}>{t.redmine?.status.name ?? STAGE_LABEL[t.stage]}</span>
                <span className="muted small">{t.projects.map((p) => p.name).join(', ')}</span>
              </div>
              <div className="next-title">{t.title}</div>
              <div className="next-action">
                <Icon
                  name="arrowRight"
                  size={14}
                />
                {t.readiness.next}
              </div>
            </div>
            <div className="next-side">
              <span className="next-pct">{t.readiness.percent}%</span>
              <ReadinessBar readiness={t.readiness} />
            </div>
          </a>
        ))}
        {active.length === 0 && <div className="empty-small">{t('setup.overview.noActive')}</div>}
      </div>
    </div>
  );
}
