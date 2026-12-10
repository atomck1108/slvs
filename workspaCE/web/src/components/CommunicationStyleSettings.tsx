import { useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { effectiveStyle, readStyle, styleBody } from '../commStyle.ts';
import { useDesk } from '../desk.ts';
import { t } from '../i18n/index.ts';
import { Field } from './SettingsView.tsx';

/**
 * «Стиль общения» в настройках проекта: как куратор и агенты задач говорят с владельцем
 * (`communicationStyle`, `board/style.rs`). Стиль проекта — в записи проекта, общий для всех проектов —
 * `POST /api/settings/style`. Доходит до новых сессий без перезапуска панели.
 */
export function CommunicationStyleCard({ project, info, onSaved }: { project: ProjectSettings; info: SettingsInfo; onSaved: (i: SettingsInfo) => void }) {
  const own = readStyle(project.communicationStyle);
  const all = readStyle(info.communicationStyle);
  const [curator, setCurator] = useState(own.curator);
  const [agents, setAgents] = useState(own.agents);
  const [gCurator, setGCurator] = useState(all.curator);
  const [gAgents, setGAgents] = useState(all.agents);
  const [busy, setBusy] = useState(false);
  const { notify } = useDesk();
  const live = effectiveStyle({ curator, agents }, { curator: gCurator, agents: gAgents });
  const save = async () => {
    setBusy(true);
    try {
      await api<SettingsInfo>('/api/settings/style', { method: 'POST', json: styleBody(gCurator, gAgents) ?? {} });
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { communicationStyle: styleBody(curator, agents) } }));
      notify(t('settings.style.saved'), 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <h2>{t('settings.style.title')}</h2>
      <p className="muted small">
        {t('settings.style.hint')}
      </p>
      <div className="prices-grid">
        <Field
          label={t('settings.style.curator')}
          hint={curator.trim() ? t('settings.style.curatorOwn') : live.curator ? t('settings.style.curatorShared', { style: live.curator }) : t('settings.style.curatorNone')}
          wide
        >
          <textarea
            rows={2}
            value={curator}
            onChange={(e) => setCurator(e.target.value)}
            aria-label={t('settings.style.curatorAria')}
          />
        </Field>
        <Field
          label={t('settings.style.agents')}
          hint={live.agents ? t('settings.style.agentsNow', { style: live.agents }) : t('settings.style.agentsLikeCurator')}
          wide
        >
          <textarea
            rows={2}
            value={agents}
            onChange={(e) => setAgents(e.target.value)}
            aria-label={t('settings.style.agentsAria')}
          />
        </Field>
        <Field
          label={t('settings.style.globalCurator')}
          hint={t('settings.style.globalHint')}
          wide
        >
          <textarea
            rows={2}
            value={gCurator}
            onChange={(e) => setGCurator(e.target.value)}
            aria-label={t('settings.style.globalCuratorAria')}
          />
        </Field>
        <Field
          label={t('settings.style.globalAgents')}
          hint={t('settings.style.agentsLikeCurator')}
          wide
        >
          <textarea
            rows={2}
            value={gAgents}
            onChange={(e) => setGAgents(e.target.value)}
            aria-label={t('settings.style.globalAgentsAria')}
          />
        </Field>
      </div>
      <div className="row-actions">
        <button
          className="btn primary"
          disabled={busy}
          onClick={() => void save()}
        >
          {t('common.save')}
        </button>
      </div>
    </section>
  );
}
