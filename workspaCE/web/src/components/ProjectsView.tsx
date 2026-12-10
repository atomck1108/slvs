import { useEffect } from 'react';
import type { RepoInfo, TaskSummary } from '../../../shared/types.ts';
import { copyText, useDesk } from '../desk.ts';
import { relativeTime, vscodeUrl } from '../format.ts';
import { t } from '../i18n/index.ts';
import { GitFetchButton } from './GitFetchButton.tsx';
import { Icon } from './Icon.tsx';

function taskIdOfBranch(branch: string | null): number | null {
  const match = branch ? /(?:^|[/_-])(\d{4,6})(?=[-_/]|$)/.exec(branch) : null;
  return match ? Number(match[1]) : null;
}

export function ProjectsView({
  repos,
  tasks,
  focus,
  loading,
  onFetched,
}: {
  repos: RepoInfo[] | null;
  tasks: TaskSummary[];
  focus: string | null;
  loading: boolean;
  onFetched: () => void;
}) {
  useEffect(() => {
    if (focus) document.getElementById(`repo-${focus}`)?.scrollIntoView({ block: 'center', behavior: 'smooth' });
  }, [focus, repos]);

  if (!repos) return <div className="page-loading">{loading ? t('setup.repos.scanning') : t('setup.repos.noData')}</div>;
  const dirty = repos.filter((r) => r.dirty > 0);
  const onTaskBranch = repos.filter((r) => taskIdOfBranch(r.currentBranch));

  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>{t('setup.repos.title')}</h1>
          <p className="muted">
            {t('setup.repos.stats', { repos: t('setup.repos.count', { n: repos.length }), branches: onTaskBranch.length, dirty: dirty.length })}
          </p>
        </div>
        <GitFetchButton
          url="/api/git/fetch"
          onDone={onFetched}
        />
      </header>
      <div className="repo-grid">
        {repos.map((repo) => (
          <RepoCard
            key={repo.name}
            repo={repo}
            tasks={tasks}
            focused={repo.name === focus}
          />
        ))}
      </div>
    </div>
  );
}

function RepoCard({ repo, tasks, focused }: { repo: RepoInfo; tasks: TaskSummary[]; focused: boolean }) {
  const { notify } = useDesk();
  const branchTask = taskIdOfBranch(repo.currentBranch);
  const title = (id: number) => tasks.find((t) => t.id === id)?.title ?? '';
  return (
    <article
      id={`repo-${repo.name}`}
      className={`card repo${focused ? ' focused' : ''}`}
    >
      <div className="repo-head">
        <h2>{repo.name}</h2>
        {repo.meta?.kind && <span className="chip tiny accent">{repo.meta.kind}</span>}
        <div className="repo-links">
          {repo.webUrl && (
            <a
              className="icon-btn"
              href={repo.webUrl}
              target="_blank"
              rel="noreferrer"
              title={repo.webUrl}
            >
              <Icon name="external" />
            </a>
          )}
          <a
            className="icon-btn"
            href={vscodeUrl(repo.path)}
            title={t('setup.repos.vscode')}
          >
            <Icon name="code" />
          </a>
          {repo.meta && (
            <a
              className="icon-btn"
              href={repo.meta.obsidianUrl}
              title={t('setup.repos.obsidian')}
            >
              <Icon name="note" />
            </a>
          )}
        </div>
      </div>
      {repo.meta?.summary && <p className="repo-summary">{repo.meta.summary}</p>}
      {repo.meta?.stack.length ? <div className="repo-stack">{repo.meta.stack.join(' · ')}</div> : null}

      {repo.error ? (
        <div className="banner error small">{repo.error}</div>
      ) : (
        <div className="repo-branch">
          <Icon
            name="branch"
            size={14}
          />
          <code
            className="bname clickable"
            onClick={() => repo.currentBranch && void copyText(repo.currentBranch, notify)}
            title={t('common.copy')}
          >
            {repo.currentBranch ?? '(detached HEAD)'}
          </code>
          {branchTask && (
            <a
              className="chip tiny accent"
              href={`#/tasks/${branchTask}`}
              title={title(branchTask)}
            >
              #{branchTask}
            </a>
          )}
          {repo.dirty > 0 && <span className="chip tiny warn">{t('setup.repos.dirtyFiles', { n: repo.dirty })}</span>}
          {!repo.hasUpstream && repo.currentBranch && <span className="chip tiny">{t('setup.repos.noUpstream')}</span>}
          {repo.ahead > 0 && <span className="chip tiny warn">{t('setup.repos.unpushed', { n: repo.ahead })}</span>}
          {repo.behind > 0 && <span className="chip tiny">↓{repo.behind}</span>}
        </div>
      )}

      <dl className="repo-facts">
        {repo.meta?.dependsOn.length ? (
          <>
            <dt>{t('setup.repos.dependsOn')}</dt>
            <dd>
              {repo.meta.dependsOn.map((d) => (
                <a
                  key={d}
                  className="chip tiny"
                  href={`#/projects/${encodeURIComponent(d)}`}
                >
                  {d}
                </a>
              ))}
            </dd>
          </>
        ) : null}
        <dt>{t('setup.repos.tasks')}</dt>
        <dd>
          {repo.taskIds.length ? (
            repo.taskIds.map((id) => (
              <a
                key={id}
                className="chip tiny"
                href={`#/tasks/${id}`}
                title={title(id)}
              >
                #{id}
              </a>
            ))
          ) : (
            <span className="muted">{t('setup.repos.noActive')}</span>
          )}
        </dd>
        <dt>{t('setup.repos.base')}</dt>
        <dd className="muted">
          {repo.base ?? '—'}
          {repo.lastFetch ? t('setup.repos.fetchAgo', { when: relativeTime(repo.lastFetch) }) : t('setup.repos.noFetch')}
        </dd>
        {repo.lastCommit && (
          <>
            <dt>{t('setup.repos.commit')}</dt>
            <dd
              className="ellipsis"
              title={repo.lastCommit.subject}
            >
              <code>{repo.lastCommit.hash}</code> {repo.lastCommit.subject}
            </dd>
          </>
        )}
      </dl>
    </article>
  );
}
