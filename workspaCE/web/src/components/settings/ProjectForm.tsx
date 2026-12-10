import { useMemo, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { ext } from '../../ext.ts';
import { t } from '../../i18n/index.ts';
import { ProjectMcpButton } from '../ProjectMcp.tsx';
import { ProjectTokensCards } from '../ProjectTokens.tsx';
import { PermissionsCard, WarmBuildCard } from '../PermissionsCard.tsx';
import { useModels } from '../ModelPicker.tsx';
import { QualitySettingsCard } from '../QualitySettings.tsx';
import { ScheduleSettingsCard } from '../ScheduleSettings.tsx';
import { CodeGraphCard } from '../CodeGraphCard.tsx';
import { ProjectBudgetCard } from '../CostSettings.tsx';
import { CommunicationStyleCard } from '../CommunicationStyleSettings.tsx';
import { EfficiencySettingsCard } from '../Efficiency.tsx';
import { McpTasksCard } from '../McpTasksCard.tsx';
import { SkillsSettingsCard } from '../SkillsSettings.tsx';
import { ConventionsCard } from '../ConventionsCard.tsx';
import { DecisionsCard } from '../DecisionsDigest.tsx';
import { OwnRepositoryCard, ProtectedPathsCard } from '../SelfProject.tsx';
import { AUTONOMY_HINT, fromDraft, toDraft, type Draft, type RepoRow } from './draft.ts';
import { Field, Toggle } from './fields.tsx';
import { ProdMcpCard, RedmineCard } from './ProjectCards.tsx';

export function ProjectForm({ project, info, onSaved, onReload }: { project: ProjectSettings; info: SettingsInfo; onSaved: (i: SettingsInfo) => void; onReload: () => void }) {
  const [d, setD] = useState<Draft>(() => toDraft(project));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const models = useModels(project.id);
  const initial = useMemo(() => JSON.stringify(toDraft(project)), [project]);
  const dirty = JSON.stringify(d) !== initial;
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => {
    setSaved(false);
    setD((x) => ({ ...x, [k]: v }));
  };
  const setRepo = (i: number, patch: Partial<RepoRow>) => set('repos', d.repos.map((r, j) => (j === i ? { ...r, ...patch } : r)));

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      let body: Record<string, unknown>;
      try {
        body = fromDraft(d, project);
      } catch {
        throw new Error(t('settings.pf.hintsNotJson'));
      }
      const next = await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: body });
      onSaved(next);
      setSaved(true);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (!confirm(t('settings.pf.removeConfirm', { name: project.name }))) return;
    try {
      const next = await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'DELETE' });
      onSaved(next);
      location.hash = `#/p/${next.projects[0]?.id ?? ''}/settings`;
    } catch (e) {
      setError(errorText(e));
    }
  };

  const isMain = info.projects[0]?.id === project.id;
  return (
    <>
      <section className="card">
        <div className="card-title">{t('settings.pf.general')}</div>
        <div className="settings-grid">
          <Field label={t('settings.pf.name')}>
            <input
              value={d.name}
              onChange={(e) => set('name', e.target.value)}
            />
          </Field>
          <Field
            label="id"
            hint={isMain ? t('settings.pf.idMain') : t('settings.pf.idFixed')}
          >
            <input
              value={project.id}
              disabled
            />
          </Field>
          <Field
            label={t('settings.pf.cwd')}
            hint={t('settings.pf.cwdHint')}
          >
            <input
              value={d.cwd}
              placeholder="~/projects/app"
              onChange={(e) => set('cwd', e.target.value)}
            />
          </Field>
          <Field
            label={t('settings.pf.reposRoot')}
            hint={t('settings.pf.reposRootHint')}
          >
            <input
              value={d.reposRoot}
              placeholder={t('settings.pf.notSet')}
              onChange={(e) => set('reposRoot', e.target.value)}
            />
          </Field>
          <Field
            label={t('settings.pf.extraDirs')}
            hint={t('settings.pf.extraDirsHint')}
            wide
          >
            <textarea
              rows={3}
              value={d.extraDirs}
              onChange={(e) => set('extraDirs', e.target.value)}
            />
          </Field>
          <Field
            label={t('settings.pf.model')}
            hint={t('settings.pf.modelHint')}
          >
            <input
              list={`models-${project.id}`}
              value={d.model}
              placeholder={t('settings.pf.modelPh')}
              onChange={(e) => set('model', e.target.value)}
            />
            <datalist id={`models-${project.id}`}>
              {(models.data?.models ?? []).map((m) => (
                <option
                  key={m.id}
                  value={m.id}
                >
                  {m.label}
                </option>
              ))}
            </datalist>
          </Field>
        </div>
      </section>

      <section className="card">
        <div className="card-title">{t('settings.pf.gitTitle')}</div>
        <div className="settings-grid">
          <Field
            label={t('settings.pf.git')}
            hint={d.git === 'ask' ? t('settings.pf.gitAskHint') : t('settings.pf.gitMergeHint')}
          >
            <select
              value={d.git}
              onChange={(e) => set('git', e.target.value as Draft['git'])}
            >
              <option value="ask">{t('settings.pf.gitAsk')}</option>
              <option value="merge">{t('settings.pf.gitMerge')}</option>
            </select>
          </Field>
          <Field
            label={t('settings.pf.autoComplete')}
            hint={t('settings.pf.autoCompleteHint')}
          >
            <select
              value={d.autoComplete}
              onChange={(e) => set('autoComplete', e.target.value as Draft['autoComplete'])}
            >
              <option value="">{t('settings.pf.acDefault')}</option>
              <option value="on">{t('common.yes')}</option>
              <option value="off">{t('common.no')}</option>
            </select>
          </Field>
          <Field
            label={t('settings.pf.permissions')}
            hint={AUTONOMY_HINT[d.autonomy]}
          >
            <select
              value={d.autonomy}
              onChange={(e) => set('autonomy', e.target.value as Draft['autonomy'])}
            >
              <option value="ask">{t('settings.pf.autAsk')}</option>
              <option value="project">{t('settings.pf.autProject')}</option>
              <option value="all">{t('settings.pf.autAll')}</option>
            </select>
          </Field>
        </div>
      </section>

      <QualitySettingsCard
        project={project}
        onSaved={onSaved}
      />
      <ScheduleSettingsCard
        project={project}
        onSaved={onSaved}
      />
      <CodeGraphCard
        project={project}
        onSaved={onSaved}
      />

      <ProjectBudgetCard
        project={project}
        onSaved={onSaved}
      />
      {ext.ProjectSettingsCards && <ext.ProjectSettingsCards project={project} redmine={d.redmine} onSaved={onSaved} />}
      <CommunicationStyleCard
        project={project}
        info={info}
        onSaved={onSaved}
      />
      <EfficiencySettingsCard
        project={project}
        onSaved={onSaved}
      />

      <section className="card">
        <div className="card-title">{t('settings.pf.repos')}</div>
        {d.repos.length === 0 && (project.foundRepos?.length ?? 0) > 0 && (
          <div className="muted small">
            {t('settings.pf.foundRepos', { dir: d.reposRoot || t('settings.pf.reposRootFallback'), list: project.foundRepos?.map((r) => r.name).join(', ') ?? '' })}
          </div>
        )}
        {d.repos.length === 0 && !project.foundRepos?.length && (
          <div className="muted small">{t('settings.pf.noRepos')}</div>
        )}
        {d.repos.map((r, i) => (
          <div
            className="repo-setting"
            key={i}
          >
            <label className="repo-default">
              <input
                type="radio"
                name={`default-${project.id}`}
                checked={(d.defaultRepo || d.repos[0]?.name || d.repos[0]?.path) === (r.name || r.path) && (d.defaultRepo ? true : i === 0)}
                onChange={() => set('defaultRepo', r.name || r.path)}
              />
              <span className="small">{t('settings.pf.repoDefault')}</span>
            </label>
            <input
              placeholder={t('settings.pf.repoName')}
              value={r.name}
              onChange={(e) => setRepo(i, { name: e.target.value })}
            />
            <input
              placeholder={t('settings.pf.repoPath')}
              value={r.path}
              onChange={(e) => setRepo(i, { path: e.target.value })}
            />
            <select
              value={r.host}
              onChange={(e) => setRepo(i, { host: e.target.value as RepoRow['host'] })}
            >
              <option value="">{t('settings.pf.repoHost')}</option>
              <option value="github">GitHub</option>
              <option value="gitlab">GitLab</option>
            </select>
            <input
              placeholder={t('settings.pf.repoUrl')}
              value={r.url}
              onChange={(e) => setRepo(i, { url: e.target.value })}
            />
            <button
              type="button"
              className="btn ghost small"
              onClick={() => set('repos', d.repos.filter((_, j) => j !== i))}
            >
              {t('settings.pf.repoRemove')}
            </button>
          </div>
        ))}
        <button
          type="button"
          className="btn small"
          onClick={() => set('repos', [...d.repos, { name: '', path: '', host: '', url: '' }])}
        >
          {t('settings.pf.addRepo')}
        </button>
      </section>

      <section className="card">
        <div className="card-title">{t('settings.pf.tasksTitle')}</div>
        <Toggle
          checked={d.githubIssues}
          onChange={(v) => set('githubIssues', v)}
          label={t('settings.pf.ghIssues')}
          hint={t('settings.pf.ghIssuesHint')}
        />
        <div className="settings-grid">
          <Field
            label="GitHub owner/name"
            hint={t('settings.pf.ghHint')}
          >
            <input
              value={d.github}
              placeholder="owner/name"
              onChange={(e) => set('github', e.target.value)}
            />
          </Field>
          <Field
            label={t('settings.pf.notes')}
            hint={t('settings.pf.notesHint')}
          >
            <input
              value={d.notesDir}
              placeholder={t('settings.pf.notesPh')}
              onChange={(e) => set('notesDir', e.target.value)}
            />
          </Field>
          <Field
            label={t('settings.pf.bugs')}
            hint={t('settings.pf.bugsHint')}
          >
            <input
              value={d.bugsFile}
              placeholder="~/project/BUGS.md"
              onChange={(e) => set('bugsFile', e.target.value)}
            />
          </Field>
        </div>
        <p className="muted small">{t('settings.pf.gitlabNote')}</p>
      </section>

      <RedmineCard
        project={project}
        d={d}
        set={set}
        info={info}
        onSecrets={onReload}
      />

      <ProdMcpCard
        project={project}
        d={d}
        set={set}
      />

      <ProjectTokensCards
        project={project}
        models={models.data?.models ?? []}
        onSaved={onSaved}
      />

      <PermissionsCard projectId={project.id} />
      <DecisionsCard
        project={project}
        onSaved={onSaved}
      />
      <ProtectedPathsCard
        project={project}
        onSaved={onSaved}
      />
      <OwnRepositoryCard projectId={project.id} />
      <WarmBuildCard
        project={project}
        onSaved={onSaved}
      />

      <section className="card">
        <div className="card-title">{t('settings.pf.mcpTitle')}</div>
        <p className="muted small">{t('settings.pf.mcpHint')}</p>
        <div className="settings-inline">
          <ProjectMcpButton projectId={project.id} />
          <span className="small muted">{t('settings.pf.openList')}</span>
        </div>
      </section>
      <SkillsSettingsCard
        project={project}
        onSaved={onSaved}
      />
      <ConventionsCard
        project={project}
        onSaved={onSaved}
      />
      <McpTasksCard
        project={project}
        onSaved={onSaved}
      />

      <div className="settings-save">
        {error && <div className="banner error">{error}</div>}
        {saved && !dirty && <span className="small muted">{t('settings.app.saved')}</span>}
        <button
          type="button"
          className="btn primary"
          disabled={busy || !dirty}
          onClick={() => void save()}
        >
          {busy ? t('common.saving') : t('common.save')}
        </button>
        <button
          type="button"
          className="btn ghost"
          disabled={busy || !dirty}
          onClick={() => setD(toDraft(project))}
        >
          {t('settings.pf.revert')}
        </button>
      </div>

      <section className="card settings-danger">
        <div className="card-title">{t('settings.pf.removeTitle')}</div>
        <p className="muted small">{t('settings.pf.removeHint')}</p>
        <button
          type="button"
          className="btn danger small"
          disabled={info.projects.length <= 1}
          onClick={() => void remove()}
        >
          {t('settings.pf.removeBtn', { name: project.name })}
        </button>
      </section>
    </>
  );
}
