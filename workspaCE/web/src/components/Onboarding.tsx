import { useState } from 'react';
import type { ProjectInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { draftId, offerDraft } from '../chatDrafts.ts';
import { useDesk } from '../desk.ts';
import { WIZARD, WIZARD_STEPS, type WizardStep } from '../onboardingText.ts';
import type { SetupStatus } from '../setupText.ts';
import { NewProject } from './settings/NewProject.tsx';
import { SetupSettings } from './SetupSettings.tsx';

/** Отметить мастер пройденным или пропущенным (`onboarding.done` в конфиге панели): сам больше не откроется. */
export function markOnboardingDone(): Promise<unknown> {
  return api('/api/settings/app', { json: { 'onboarding.done': true } });
}

function Mark({ ok, yes, no }: { ok: boolean; yes: string; no: string }) {
  return <p className={ok ? 'small onboarding-ok' : 'small muted'}>{ok ? `✓ ${yes}` : `– ${no}`}</p>;
}

/**
 * Мастер первого запуска (`#/p/_welcome/settings`): программы → доступ к модели → проект → куратор.
 * Сам открывается на чистом профиле (`shouldOpenWizard`, App), из Настроек — вкладкой «Первый запуск».
 * Тексты — `onboardingText.ts`.
 */
export function Onboarding({
  projects,
  currentProject,
  onProjectsChanged,
  onDone,
  showChat,
}: {
  projects: ProjectInfo[];
  /** Проект шапки: к его куратору ведёт последний шаг, если в мастере проект не добавляли. */
  currentProject: string;
  onProjectsChanged: () => void;
  /** Мастер пройден или пропущен (флаг уже сохранён). */
  onDone: () => void;
  showChat: (c: { project: string; key: string | null; page?: boolean }) => void;
}) {
  const { notify } = useDesk();
  const [index, setIndex] = useState(0);
  const step: WizardStep = WIZARD_STEPS[index];
  const [tools, setTools] = useState<SetupStatus | null>(null);
  const [accessTick, setAccessTick] = useState(0);
  const access = useApi<SetupStatus>(step === 'access' ? '/api/setup' : null, accessTick);
  const [created, setCreated] = useState<{ id: string; name: string } | null>(null);
  const [busy, setBusy] = useState(false);

  const target = projects.find((p) => p.id === created?.id) ?? projects.find((p) => p.id === currentProject) ?? projects.find((p) => p.features.board) ?? projects[0] ?? null;
  const stepDone: Record<WizardStep, boolean> = {
    tools: Boolean(tools && tools.missing.length === 0 && !tools.run.running),
    access: Boolean(access.data && (access.data.claudeLogin || access.data.proxyRunning)),
    project: Boolean(created),
    curator: false,
  };
  const last = index === WIZARD_STEPS.length - 1;

  const finish = async (go: string | null) => {
    setBusy(true);
    try {
      await markOnboardingDone();
      onDone();
      if (go !== null) location.hash = go;
      return true;
    } catch (e) {
      notify(`${WIZARD.saveError}: ${errorText(e)}`, 'error');
      return false;
    } finally {
      setBusy(false);
    }
  };
  const home = () => (target ? `#/p/${encodeURIComponent(target.id)}` : '#/');
  const openCurator = async () => {
    if (!target) return;
    const hash = target.features.board ? `#/p/${encodeURIComponent(target.id)}/board` : `#/p/${encodeURIComponent(target.id)}`;
    if (!(await finish(hash))) return;
    // Черновик — до открытия чата: новое поле прочтёт его из хранилища, уже открытое — из события.
    offerDraft(draftId(target.id, null), WIZARD.curator.draft);
    showChat({ project: target.id, key: null, page: true });
  };

  return (
    <div className="page onboarding">
      <header className="page-head">
        <div>
          <h1>{WIZARD.title}</h1>
          <p className="muted small">{WIZARD.intro}</p>
        </div>
        <button
          type="button"
          className="btn ghost small"
          disabled={busy}
          onClick={() => void finish(home())}
        >
          {WIZARD.skipAll}
        </button>
      </header>
      <ol className="onboarding-steps">
        {WIZARD_STEPS.map((s, i) => (
          <li
            key={s}
            className={i === index ? 'active' : i < index ? 'passed' : ''}
          >
            <button
              type="button"
              className="link-btn"
              onClick={() => setIndex(i)}
            >
              <span className="onboarding-num">{i + 1}</span>
              {WIZARD.stepLabel[s]}
            </button>
          </li>
        ))}
      </ol>

      {step === 'tools' && (
        <>
          <p className="small">{WIZARD.tools.lead}</p>
          <SetupSettings onStatus={setTools} />
        </>
      )}

      {step === 'access' && (
        <>
          <p className="small">{WIZARD.access.lead}</p>
          <section className="card">
            <div className="card-title">{WIZARD.access.subscriptionTitle}</div>
            <ol className="steps-list small">
              {WIZARD.access.subscriptionSteps.map((t) => (
                <li key={t}>{t}</li>
              ))}
            </ol>
            {access.data && !access.data.tools.some((t) => t.key === 'claude' && t.found) ? (
              <p className="small error">{WIZARD.access.claudeMissing}</p>
            ) : (
              <Mark
                ok={Boolean(access.data?.claudeLogin)}
                yes={WIZARD.access.subscriptionOk}
                no={WIZARD.access.subscriptionMissing}
              />
            )}
            <div className="settings-inline">
              <button
                type="button"
                className="btn small"
                disabled={access.loading}
                onClick={() => setAccessTick((t) => t + 1)}
              >
                {WIZARD.access.check}
              </button>
            </div>
          </section>
          <section className="card">
            <div className="card-title">{WIZARD.access.proxyTitle}</div>
            <p className="small">{WIZARD.access.proxyText}</p>
            <Mark
              ok={Boolean(access.data?.proxyRunning)}
              yes={WIZARD.access.proxyOk}
              no={WIZARD.access.proxyMissing}
            />
            <div className="settings-inline">
              <a
                className="btn small"
                href="#/p/_cliproxy/settings"
              >
                {WIZARD.access.proxyLink}
              </a>
            </div>
            <p className="muted small">{WIZARD.access.proxyReturn}</p>
          </section>
          {access.error && <p className="error small">{access.error}</p>}
        </>
      )}

      {step === 'project' && (
        <>
          <p className="small">{WIZARD.project.lead}</p>
          {created && <p className="small onboarding-ok">✓ {WIZARD.project.created(created.name)}</p>}
          <NewProject
            key={created?.id ?? 'new'}
            stay
            onCreated={(next) => {
              const p = next.projects[next.projects.length - 1];
              if (p) setCreated({ id: p.id, name: p.name });
              onProjectsChanged();
            }}
          />
        </>
      )}

      {step === 'curator' && (
        <section className="card">
          <div className="card-title">{WIZARD.curator.lead}</div>
          <ul className="small onboarding-points">
            {WIZARD.curator.points.map((t) => (
              <li key={t}>{t}</li>
            ))}
          </ul>
          {target ? (
            <>
              {!target.features.board && <p className="muted small">{WIZARD.curator.noBoard}</p>}
              <div className="settings-inline">
                <button
                  type="button"
                  className="btn primary"
                  disabled={busy}
                  onClick={() => void openCurator()}
                >
                  {WIZARD.curator.open}
                </button>
              </div>
            </>
          ) : (
            <>
              <p className="muted small">{WIZARD.curator.noProject}</p>
              <div className="settings-inline">
                <button
                  type="button"
                  className="btn small"
                  onClick={() => setIndex(WIZARD_STEPS.indexOf('project'))}
                >
                  {WIZARD.curator.toProject}
                </button>
              </div>
            </>
          )}
        </section>
      )}

      <footer className="onboarding-nav">
        <button
          type="button"
          className="btn ghost"
          disabled={index === 0 || busy}
          onClick={() => setIndex((i) => Math.max(0, i - 1))}
        >
          {WIZARD.back}
        </button>
        {last ? (
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={() => void finish(home())}
          >
            {target ? WIZARD.finish : WIZARD.skipStep}
          </button>
        ) : (
          <button
            type="button"
            className={stepDone[step] ? 'btn primary' : 'btn'}
            onClick={() => setIndex((i) => i + 1)}
          >
            {stepDone[step] ? WIZARD.next : WIZARD.skipStep}
          </button>
        )}
      </footer>
    </div>
  );
}
