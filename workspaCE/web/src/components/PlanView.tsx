import type { PlanDoc } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { Icon } from './Icon.tsx';
import { Markdown } from './Markdown.tsx';

export function PlanView({ tick }: { tick: number }) {
  const { data, error, loading } = useApi<PlanDoc | null>('/api/plan', tick);
  if (error) return <div className="page"><div className="banner error">{error}</div></div>;
  if (!data) {
    return (
      <div className="page-loading">{loading ? 'Читаю «План работ»…' : 'Файла «План работ.md» в волте нет'}</div>
    );
  }
  return (
    <div className="page narrow">
      <header className="page-head">
        <div>
          <h1>План работ</h1>
          <p className="muted">
            Obsidian · {data.relPath}
            {data.updated ? ` · обновлён ${data.updated}` : ''}
          </p>
        </div>
        <a
          className="btn"
          href={data.obsidianUrl}
        >
          <Icon name="note" /> Открыть в Obsidian
        </a>
      </header>
      <section className="card">
        <Markdown
          text={data.body.replace(/^#\s+План работ\s*\n/, '')}
          className="plan-body"
        />
      </section>
    </div>
  );
}
