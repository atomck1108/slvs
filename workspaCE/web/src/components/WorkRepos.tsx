import type { ProjectInfo, RepoInfo } from '../../../shared/types.ts';
import { useApi } from '../api.ts';
import { relativeTime } from '../format.ts';
import { GitFetchButton } from './GitFetchButton.tsx';
import { Icon } from './Icon.tsx';

/** Репозитории рабочего проекта: ветка, правки, расхождение с upstream, задачи с ветками. */
export function WorkRepos({ project, tick }: { project: ProjectInfo; tick: number }) {
  const { data, error, loading, reload } = useApi<RepoInfo[]>(`/api/p/${project.id}/repos`, tick);
  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>Репозитории · {project.name}</h1>
          <p className="muted">{data ? `${data.length} репозиториев` : loading ? 'Сканирую…' : ''}</p>
        </div>
        <GitFetchButton
          url={`/api/p/${project.id}/git/fetch`}
          onDone={() => void reload(true)}
        />
      </header>
      {error && <div className="banner error">{error}</div>}
      <div className="repo-grid">
        {(data ?? []).map((r) => (
          <section
            key={r.name}
            className="card repo-card"
          >
            <h2 className="card-title">
              <Icon name="folder" /> {r.name}
              {r.webUrl && (
                <a
                  className="link-small"
                  href={r.webUrl}
                  target="_blank"
                  rel="noreferrer"
                >
                  origin <Icon
                    name="external"
                    size={12}
                  />
                </a>
              )}
            </h2>
            {r.error ? (
              <div className="banner error">{r.error}</div>
            ) : (
              <>
                <div className="repo-line">
                  <Icon
                    name="branch"
                    size={14}
                  />
                  <code className="bname">{r.currentBranch ?? '—'}</code>
                  {r.dirty > 0 && <span className="chip tiny warn">{r.dirty} не закоммичено</span>}
                  {r.ahead > 0 && <span className="chip tiny accent">↑{r.ahead}</span>}
                  {r.behind > 0 && <span className="chip tiny">↓{r.behind}</span>}
                  {!r.hasUpstream && r.currentBranch && <span className="chip tiny muted">нет upstream</span>}
                </div>
                {r.lastCommit && (
                  <p className="muted small ellipsis">
                    {r.lastCommit.hash} · {r.lastCommit.subject} · {relativeTime(r.lastCommit.date)}
                  </p>
                )}
                {(r.taskKeys?.length ?? 0) > 0 && (
                  <div className="repo-tasks">
                    {r.taskKeys?.map((k) => (
                      <a
                        key={k}
                        className="chip tiny"
                        href={`#/p/${project.id}/t/${encodeURIComponent(k)}`}
                      >
                        {k}
                      </a>
                    ))}
                  </div>
                )}
                <p className="muted small">{r.path}</p>
              </>
            )}
          </section>
        ))}
      </div>
    </div>
  );
}
