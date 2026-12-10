import { TaskChatButton } from './TaskChatButton.tsx';
import { useState } from 'react';
import type { BranchState, TaskDetail, TaskProject } from '../../../shared/types.ts';
import { useApi, useLocalStorage } from '../api.ts';
import { copyText, shortPath, useDesk } from '../desk.ts';
import {
  branchChips,
  branchLinks,
  dateTime,
  formatSize,
  isUrgent,
  relativeTime,
  trackerTone,
  vscodeUrl,
} from '../format.ts';
import { t, tMap } from '../i18n/index.ts';
import { taskActions } from '../prompts.ts';
import { TaskPlanCard } from './AgentPlan.tsx';
import { ToRedmineBoard } from './RedmineBoard.tsx';
import { TaskCostCard, TaskCostChip, scrollToCostCard, useTaskCost } from './Budget.tsx';
import { Icon } from './Icon.tsx';
import { Markdown } from './Markdown.tsx';
import { NewNoteDialog } from './NewNoteDialog.tsx';
import { RedmineActions } from './RedmineDialogs.tsx';
import { ReadinessSteps } from './Readiness.tsx';
import { ext } from '../ext.ts';

type Tab = 'redmine' | 'note' | 'git';

const SOURCE_LABEL: Record<TaskProject['source'], string> = tMap({
  note: 'board.detail.source.note',
  branch: 'board.detail.source.branch',
  guess: 'board.detail.source.guess',
});

export function TaskDetailView({ taskId, tick, onBack, project }: { taskId: number; tick: number; onBack: () => void; project?: string }) {
  const { data: task, error, loading, reload } = useApi<TaskDetail>(`/api/tasks/${taskId}`, tick);
  const [tab, setTab] = useLocalStorage<Tab>('desk.detailTab', 'redmine');
  const [noteDialog, setNoteDialog] = useState(false);
  const { askClaude } = useDesk();
  // Траты агентов: чаты задачи (task_key — номер Redmine), их субагенты и задачи доски из неё.
  const cost = useTaskCost(String(taskId), null, tick);

  if (!task) {
    return (
      <div className="detail">
        {error ? <div className="banner error">{error}</div> : <div className="detail-loading">{loading ? t('board.detail.loading') : ''}</div>}
      </div>
    );
  }

  const r = task.redmine;
  const intake = taskActions(task).find((a) => a.key === 'intake');
  const nextAction = taskActions(task).find((a) => a.key === 'next');

  return (
    <div className="detail">
      <button
        className="back-btn"
        onClick={onBack}
      >
        <Icon name="back" /> {t('board.detail.back')}
      </button>

      <header className="detail-head">
        <div className="detail-kicker">
          <span className={`tracker-dot ${trackerTone(r?.tracker)}`} />
          {r ? (
            <a
              href={r.url}
              target="_blank"
              rel="noreferrer"
              className="kicker-link"
            >
              #{task.id} · {r.tracker} <Icon name="external" size={13} />
            </a>
          ) : (
            <span>#{task.id}</span>
          )}
          {r && isUrgent(r.priority) && <span className="prio">{r.priority}</span>}
          {loading && <span className="spinner small" />}
        </div>
        <h1>{task.title}</h1>
        {r && r.subject !== task.title && <p className="detail-subject">{t('board.detail.redmineSubject', { subject: r.subject })}</p>}
        <div className="detail-meta">
          {r ? <span className={`pill stage-${task.stage}`}>{r.status.name}</span> : <span className="pill">{t('board.detail.notInRedmine')}</span>}
          {r && <span>{r.project}</span>}
          {r && <span>{t('board.detail.author', { name: r.author })}</span>}
          {r && <span title={dateTime(r.updatedOn)}>{t('board.detail.updatedAgo', { when: relativeTime(r.updatedOn) })}</span>}
          {r && ext.redmineIssueMeta?.(r)}
          {r?.vectors.map((v) => (
            <span
              key={v}
              className="chip tiny"
            >
              {v}
            </span>
          ))}
        </div>
        <div className="detail-actions">
          {intake && (
            <button
              className="btn primary"
              onClick={() => askClaude(task.id, intake.text)}
              title={intake.hint}
            >
              <Icon name="claude" /> {t('board.detail.startWithClaude')}
            </button>
          )}
          {project && <TaskChatButton target={{ project, redmine: task.id, label: `#${task.id} · ${task.title}` }} />}
          {task.note ? (
            <a
              className="btn"
              href={task.note.obsidianUrl}
            >
              <Icon name="note" /> {t('board.detail.openObsidian')}
            </a>
          ) : (
            r && (
              <button
                className="btn"
                onClick={() => setNoteDialog(true)}
              >
                <Icon name="plus" /> {t('board.detail.createNote')}
              </button>
            )
          )}
          {r && (
            <a
              className="btn"
              href={r.url}
              target="_blank"
              rel="noreferrer"
            >
              <Icon name="external" /> Redmine
            </a>
          )}
          <ToRedmineBoard
            taskId={task.id}
            hasRedmine={Boolean(r)}
          />
          {r && project && (
            <RedmineActions
              project={project}
              issue={task.id}
              onDone={() => void reload(true)}
            />
          )}
          <button
            className="btn ghost"
            onClick={() => void reload(true)}
            title={t('board.detail.reloadTitle')}
          >
            <Icon name="refresh" />
          </button>
        </div>
      </header>

      <section className="card readiness-card">
        <div className="readiness-head">
          <div className="readiness-pct">
            <span className="pct-num">{task.readiness.percent}</span>
            <span className="pct-sign">%</span>
          </div>
          <div className="readiness-next">
            <span className="label">{t('board.detail.nextStep')}</span>
            <strong>{task.readiness.next ?? t('board.detail.allDone')}</strong>
          </div>
          <TaskCostChip
            data={cost}
            noDataHint
            onOpen={scrollToCostCard}
          />
          {nextAction && (
            <button
              className="btn"
              onClick={() => askClaude(task.id, nextAction.text)}
            >
              <Icon name="claude" /> {t('board.detail.doWithClaude')}
            </button>
          )}
        </div>
        <ReadinessSteps readiness={task.readiness} />
        {task.readiness.warnings.length > 0 && (
          <ul className="warnings">
            {task.readiness.warnings.map((w) => (
              <li key={w}>
                <Icon
                  name="alert"
                  size={14}
                />
                {w.replace(/^⚠️\s*/, '')}
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* План ассистента чата этой задачи (`board/chat_plan.rs`): виден, когда в нём есть пункты. */}
      <TaskPlanCard
        projectId={project ?? ''}
        chatKey={String(taskId)}
        tick={tick}
      />

      <ProjectsCard task={task} />

      <TaskCostCard data={cost} />

      <div
        className="tabs"
        role="tablist"
      >
        {(
          [
            ['redmine', 'Redmine', task.redmineDetail?.journals.length || null],
            ['note', t('board.detail.tab.note'), null],
            ['git', t('board.detail.tab.commits'), Object.values(task.commits).reduce((n, list) => n + list.length, 0) || null],
          ] as const
        ).map(([key, label, count]) => (
          <button
            key={key}
            role="tab"
            aria-selected={tab === key}
            className={`tab${tab === key ? ' active' : ''}`}
            onClick={() => setTab(key)}
          >
            {label}
            {count ? <span className="tab-count">{count}</span> : null}
          </button>
        ))}
      </div>

      {tab === 'redmine' && <RedmineTab task={task} />}
      {tab === 'note' && (
        <NoteTab
          task={task}
          onCreate={() => setNoteDialog(true)}
        />
      )}
      {tab === 'git' && <GitTab task={task} />}

      {noteDialog && (
        <NewNoteDialog
          task={task}
          onClose={() => setNoteDialog(false)}
          onCreated={() => {
            setNoteDialog(false);
            setTab('note');
            void reload();
          }}
        />
      )}
    </div>
  );
}

function ProjectsCard({ task }: { task: TaskDetail }) {
  const { repos } = useDesk();
  if (task.projects.length === 0) {
    return (
      <section className="card">
        <h2 className="card-title">{t('board.detail.projects')}</h2>
        <p className="muted">
          {t('board.detail.projectsUnknown')}
        </p>
      </section>
    );
  }
  return (
    <section className="card">
      <h2 className="card-title">
        {t('board.detail.projects')} <span className="muted">· {t('board.detail.projectsHint')}</span>
      </h2>
      <div className="projects-table">
        {task.projects.map((p) => {
          const repo = repos.get(p.name);
          const branches = task.branches.filter((b) => b.repo === p.name);
          return (
            <div
              key={p.name}
              className="prow"
            >
              <div className="prow-name">
                <a href={`#/projects/${encodeURIComponent(p.name)}`}>{p.name}</a>
                <span className={`src-tag ${p.source}`}>{SOURCE_LABEL[p.source]}</span>
                {!p.known && <span className="src-tag guess">{t('board.detail.notLocal')}</span>}
                {repo?.meta?.stack.length ? <span className="prow-stack">{repo.meta.stack.slice(0, 3).join(' · ')}</span> : null}
              </div>
              <div className="prow-branches">
                {branches.length === 0 && (
                  <span className="muted">
                    {p.source === 'guess' ? t('board.detail.noBranchGuess') : t('board.detail.noBranch')}
                  </span>
                )}
                {branches.map((b) => (
                  <BranchLine
                    key={b.branch}
                    b={b}
                    webUrl={repo?.webUrl ?? null}
                    hasMr={Boolean(task.note?.mrLinks.length)}
                  />
                ))}
              </div>
              <div className="prow-actions">
                {repo && (
                  <a
                    className="icon-btn"
                    href={vscodeUrl(repo.path)}
                    title={t('board.detail.openVscode', { path: repo.path })}
                  >
                    <Icon name="code" />
                  </a>
                )}
                {repo?.meta && (
                  <a
                    className="icon-btn"
                    href={repo.meta.obsidianUrl}
                    title={t('board.detail.projectNote')}
                  >
                    <Icon name="note" />
                  </a>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

export function BranchLine({ b, webUrl, hasMr, local = false }: { b: BranchState; webUrl: string | null; hasMr: boolean; local?: boolean }) {
  const { notify } = useDesk();
  const links = branchLinks(webUrl, b.branch, b.base);
  const canOpenMr = !local && links && b.onRemote && b.ahead > 0 && !b.merged && !hasMr;
  return (
    <div className="bline">
      <Icon
        name={b.merged ? 'merge' : 'branch'}
        size={14}
      />
      <code className="bname">{b.branch}</code>
      <button
        className="icon-btn tiny"
        onClick={() => void copyText(b.branch, notify)}
        title={t('board.detail.copyBranch')}
      >
        <Icon
          name="copy"
          size={13}
        />
      </button>
      <span className="bchips">
        {branchChips(b, local).map((c) => (
          <span
            key={c.text}
            className={`chip tiny ${c.tone}`}
          >
            {c.text}
          </span>
        ))}
      </span>
      {links && b.onRemote && (
        <a
          className="link-small"
          href={links.tree}
          target="_blank"
          rel="noreferrer"
        >
          {t('board.detail.onOrigin')} <Icon name="external" size={12} />
        </a>
      )}
      {canOpenMr && (
        <a
          className="link-small strong"
          href={links.newMr}
          target="_blank"
          rel="noreferrer"
        >
          {t('board.detail.createMr')} <Icon name="external" size={12} />
        </a>
      )}
    </div>
  );
}

function RedmineTab({ task }: { task: TaskDetail }) {
  const d = task.redmineDetail;
  if (!task.redmine) return <div className="empty-small">{t('board.detail.noRedmineTask')}</div>;
  if (!d) return <div className="empty-small">{t('board.detail.redmineLoadFailed')}</div>;
  return (
    <div className="tab-body">
      <section className="card">
        <h2 className="card-title">{t('board.detail.description')}</h2>
        {d.description.trim() ? (
          <Markdown
            text={d.description}
            attachments={d.attachments}
          />
        ) : (
          <p className="muted">{t('board.detail.noDescription')}</p>
        )}
        {d.attachments.length > 0 && (
          <div className="attachments">
            {d.attachments.map((a) => (
              <a
                key={a.id}
                className="attachment"
                href={`/api/redmine/attachments/${a.id}`}
                target="_blank"
                rel="noreferrer"
              >
                <Icon name="clip" />
                <span>{a.filename}</span>
                <span className="muted">{formatSize(a.size)}</span>
              </a>
            ))}
          </div>
        )}
      </section>
      {d.journals.length > 0 && (
        <section className="card">
          <h2 className="card-title">{t('board.detail.history')}</h2>
          <ol className="journal">
            {d.journals.map((j) => (
              <li key={j.id}>
                <div className="journal-head">
                  <strong>{j.user}</strong>
                  <span
                    className="muted"
                    title={dateTime(j.createdOn)}
                  >
                    {relativeTime(j.createdOn)}
                  </span>
                </div>
                {j.changes.length > 0 && (
                  <div className="journal-changes">
                    {j.changes.map((c) => (
                      <span
                        key={c}
                        className="chip tiny"
                      >
                        {c}
                      </span>
                    ))}
                  </div>
                )}
                {j.notes && (
                  <Markdown
                    text={j.notes}
                    attachments={d.attachments}
                  />
                )}
              </li>
            ))}
          </ol>
        </section>
      )}
    </div>
  );
}

function NoteTab({ task, onCreate }: { task: TaskDetail; onCreate: () => void }) {
  const { status, askClaude } = useDesk();
  if (!task.note || !task.noteBody) {
    const intake = taskActions(task).find((a) => a.key === 'intake');
    return (
      <div className="empty-card">
        <Icon
          name="note"
          size={28}
        />
        <p>{t('board.detail.noNote')}</p>
        <div className="row-gap">
          {intake && (
            <button
              className="btn primary"
              onClick={() => askClaude(task.id, intake.text)}
            >
              <Icon name="claude" /> {t('board.detail.analyzeWithClaude')}
            </button>
          )}
          {task.redmine && (
            <button
              className="btn"
              onClick={onCreate}
            >
              <Icon name="plus" /> {t('board.detail.emptyNote')}
            </button>
          )}
        </div>
      </div>
    );
  }
  const n = task.note;
  return (
    <div className="tab-body">
      <section className="card">
        <div className="note-head">
          <div>
            <div className="muted small">{shortPath(n.absPath, status)}</div>
            <div className="note-meta">
              {n.status && <span className="chip tiny accent">{n.status}</span>}
              {n.kind && <span className="chip tiny">{n.kind}</span>}
              {n.updated && <span className="muted small">{t('board.detail.updatedOn', { when: n.updated })}</span>}
            </div>
          </div>
          <a
            className="btn"
            href={n.obsidianUrl}
          >
            <Icon name="note" /> {t('board.detail.openObsidian')}
          </a>
        </div>
        <Markdown
          text={task.noteBody}
          className="note-body"
        />
      </section>
    </div>
  );
}

export function GitTab({ task }: { task: Pick<TaskDetail, 'branches' | 'commits' | 'dirtyFiles'> }) {
  if (task.branches.length === 0) return <div className="empty-small">{t('board.detail.noBranches')}</div>;
  return (
    <div className="tab-body">
      {task.branches.map((b) => {
        const commits = task.commits[`${b.repo}:${b.branch}`] ?? [];
        const dirty = b.isCurrent ? (task.dirtyFiles[b.repo] ?? []) : [];
        return (
          <section
            key={`${b.repo}:${b.branch}`}
            className="card"
          >
            <h2 className="card-title">
              {b.repo} <code className="bname">{b.branch}</code>
              <span className="muted"> → {b.base}</span>
            </h2>
            {commits.length === 0 ? (
              <p className="muted">{b.merged ? t('board.detail.allMerged') : t('board.detail.noCommits')}</p>
            ) : (
              <ul className="commits">
                {commits.map((c) => (
                  <li key={c.hash}>
                    <code>{c.hash}</code>
                    <span className="commit-subject">{c.subject}</span>
                    <span
                      className="muted small"
                      title={dateTime(c.date)}
                    >
                      {relativeTime(c.date)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
            {dirty.length > 0 && (
              <>
                <h3 className="sub-title warn-text">{t('board.detail.uncommitted', { n: b.dirty })}</h3>
                <ul className="files">
                  {dirty.map((f) => (
                    <li key={f}>
                      <code>{f}</code>
                    </li>
                  ))}
                </ul>
              </>
            )}
          </section>
        );
      })}
    </div>
  );
}
