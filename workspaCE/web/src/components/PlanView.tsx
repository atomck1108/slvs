import type { PlanDoc } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { t } from '../i18n/index.ts';
import { Icon } from './Icon.tsx';
import { Markdown } from './Markdown.tsx';

export function PlanView({ tick }: { tick: number }) {
  const { data, error, loading } = useApi<PlanDoc | null>('/api/plan', tick);
  if (error) return <div className="page"><div className="banner error">{error}</div></div>;
  if (!data) {
    return (
      <div className="page-loading">{loading ? t('board.planView.loading') : t('board.planView.missing')}</div>
    );
  }
  return (
    <div className="page narrow">
      <header className="page-head">
        <div>
          <h1>{t('board.planView.title')}</h1>
          <p className="muted">
            Obsidian · {data.relPath}
            {data.updated ? ` · ${t('board.planView.updated', { when: data.updated })}` : ''}
          </p>
        </div>
        <a
          className="btn"
          href={data.obsidianUrl}
        >
          <Icon name="note" /> {t('board.planView.openObsidian')}
        </a>
      </header>
      <section className="card">
        <Markdown
          text={data.body.replace(/^#\s+(План работ|Work plan)\s*\n/, '')} // i18n-ok: heading of the vault note
          className="plan-body"
        />
      </section>
    </div>
  );
}
