import { useMemo, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../../shared/types.ts';
import { api, errorText } from '../../api.ts';
import { ext } from '../../ext.ts';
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
        throw new Error('Подсказки репозиториев — не JSON');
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
    if (!confirm(`Убрать проект «${project.name}» из S.L.V.S.? Удаляются только его настройки; папки и файлы на диске остаются.`)) return;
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
        <div className="card-title">Основное</div>
        <div className="settings-grid">
          <Field label="Название">
            <input
              value={d.name}
              onChange={(e) => set('name', e.target.value)}
            />
          </Field>
          <Field
            label="id"
            hint={isMain ? 'главный проект (первый в списке)' : 'в адресах панели, не меняется'}
          >
            <input
              value={project.id}
              disabled
            />
          </Field>
          <Field
            label="Рабочая папка Claude"
            hint="по умолчанию — первый репозиторий или папка репозиториев"
          >
            <input
              value={d.cwd}
              placeholder="~/projects/app"
              onChange={(e) => set('cwd', e.target.value)}
            />
          </Field>
          <Field
            label="Папка репозиториев"
            hint="все подпапки с .git — репозитории проекта"
          >
            <input
              value={d.reposRoot}
              placeholder="не задана"
              onChange={(e) => set('reposRoot', e.target.value)}
            />
          </Field>
          <Field
            label="Дополнительные папки"
            hint="по одной в строке; пусто — репозитории и заметки проекта"
            wide
          >
            <textarea
              rows={3}
              value={d.extraDirs}
              onChange={(e) => set('extraDirs', e.target.value)}
            />
          </Field>
          <Field
            label="Модель по умолчанию"
            hint="пусто — общая модель панели"
          >
            <input
              list={`models-${project.id}`}
              value={d.model}
              placeholder="из общих настроек"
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
        <div className="card-title">Git и автономия</div>
        <div className="settings-grid">
          <Field
            label="Публикация в git"
            hint={d.git === 'ask' ? 'git push, PR и MR — только владелец' : 'коммит, пуш, PR/MR и слияние без вопроса'}
          >
            <select
              value={d.git}
              onChange={(e) => set('git', e.target.value as Draft['git'])}
            >
              <option value="ask">Вручную (ask)</option>
              <option value="merge">Сама (merge)</option>
            </select>
          </Field>
          <Field
            label="Автопуть доски"
            hint="задачи сами идут до Done (только при merge)"
          >
            <select
              value={d.autoComplete}
              onChange={(e) => set('autoComplete', e.target.value as Draft['autoComplete'])}
            >
              <option value="">Как у доски</option>
              <option value="on">Да</option>
              <option value="off">Нет</option>
            </select>
          </Field>
          <Field
            label="Разрешения"
            hint={AUTONOMY_HINT[d.autonomy]}
          >
            <select
              value={d.autonomy}
              onChange={(e) => set('autonomy', e.target.value as Draft['autonomy'])}
            >
              <option value="ask">Спрашивать</option>
              <option value="project">В папках проекта — без карточек</option>
              <option value="all">Всё, кроме опасного</option>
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
        <div className="card-title">Репозитории</div>
        {d.repos.length === 0 && (project.foundRepos?.length ?? 0) > 0 && (
          <div className="muted small">
            Найдены в папке {d.reposRoot || 'репозиториев'}: {project.foundRepos?.map((r) => r.name).join(', ')}. Добавьте репозитории ниже, чтобы задать их явно.
          </div>
        )}
        {d.repos.length === 0 && !project.foundRepos?.length && (
          <div className="muted small">Нет — без git-репозитория у проекта нет доски, и задачи на неё не заводятся. Добавьте папку с репозиторием.</div>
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
              <span className="small">по умолчанию</span>
            </label>
            <input
              placeholder="имя (по умолчанию — папка)"
              value={r.name}
              onChange={(e) => setRepo(i, { name: e.target.value })}
            />
            <input
              placeholder="папка, ~/projects/app"
              value={r.path}
              onChange={(e) => setRepo(i, { path: e.target.value })}
            />
            <select
              value={r.host}
              onChange={(e) => setRepo(i, { host: e.target.value as RepoRow['host'] })}
            >
              <option value="">хостинг: по адресу</option>
              <option value="github">GitHub</option>
              <option value="gitlab">GitLab</option>
            </select>
            <input
              placeholder="remote: https://gitlab.example.com/g/app (пусто — из origin)"
              value={r.url}
              onChange={(e) => setRepo(i, { url: e.target.value })}
            />
            <button
              type="button"
              className="btn ghost small"
              onClick={() => set('repos', d.repos.filter((_, j) => j !== i))}
            >
              Убрать
            </button>
          </div>
        ))}
        <button
          type="button"
          className="btn small"
          onClick={() => set('repos', [...d.repos, { name: '', path: '', host: '', url: '' }])}
        >
          + Репозиторий
        </button>
      </section>

      <section className="card">
        <div className="card-title">Задачи и заметки</div>
        <Toggle
          checked={d.githubIssues}
          onChange={(v) => set('githubIssues', v)}
          label="Issues и PR GitHub"
          hint="из репозитория ниже или первого репозитория на github.com"
        />
        <div className="settings-grid">
          <Field
            label="GitHub owner/name"
            hint="пусто — по remote репозиториев"
          >
            <input
              value={d.github}
              placeholder="owner/name"
              onChange={(e) => set('github', e.target.value)}
            />
          </Field>
          <Field
            label="Заметки задач в волте"
            hint="папка в Obsidian"
          >
            <input
              value={d.notesDir}
              placeholder="Проект/задачи"
              onChange={(e) => set('notesDir', e.target.value)}
            />
          </Field>
          <Field
            label="Реестр багов"
            hint="Markdown-таблица"
          >
            <input
              value={d.bugsFile}
              placeholder="~/project/BUGS.md"
              onChange={(e) => set('bugsFile', e.target.value)}
            />
          </Field>
        </div>
        <p className="muted small">Issues GitLab как источник задач пока не подтягиваются; PR/MR по GitLab открываются через glab.</p>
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
        <div className="card-title">MCP и скиллы проекта</div>
        <p className="muted small">Свои серверы и скиллы проекта ведут владелец и куратор; изменения — карточками на решение.</p>
        <div className="settings-inline">
          <ProjectMcpButton projectId={project.id} />
          <span className="small muted">открыть список</span>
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
        {saved && !dirty && <span className="small muted">Сохранено · действует сразу</span>}
        <button
          type="button"
          className="btn primary"
          disabled={busy || !dirty}
          onClick={() => void save()}
        >
          {busy ? 'Сохраняю…' : 'Сохранить'}
        </button>
        <button
          type="button"
          className="btn ghost"
          disabled={busy || !dirty}
          onClick={() => setD(toDraft(project))}
        >
          Отменить правки
        </button>
      </div>

      <section className="card settings-danger">
        <div className="card-title">Убрать проект</div>
        <p className="muted small">Из S.L.V.S. уходят только настройки проекта и его ключи. Папки, репозитории, заметки и чаты на диске остаются.</p>
        <button
          type="button"
          className="btn danger small"
          disabled={info.projects.length <= 1}
          onClick={() => void remove()}
        >
          Убрать «{project.name}»
        </button>
      </section>
    </>
  );
}
