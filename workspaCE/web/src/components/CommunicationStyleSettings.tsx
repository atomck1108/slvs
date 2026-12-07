import { useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText } from '../api.ts';
import { effectiveStyle, readStyle, styleBody } from '../commStyle.ts';
import { useDesk } from '../desk.ts';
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
      notify('Стиль общения сохранён', 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <h2>Стиль общения</h2>
      <p className="muted small">
        Как куратор и агенты задач говорят с вами: свободный текст, например «кратко и по делу, без воды», «подробно, с объяснением причин», «на ты». Пусто — как
        сейчас. Действует на новые сессии; куратору — после перезапуска.
      </p>
      <div className="prices-grid">
        <Field
          label="Куратор"
          hint={curator.trim() ? 'стиль этого проекта' : live.curator ? `пусто — общий: «${live.curator}»` : 'пусто — как сейчас'}
          wide
        >
          <textarea
            rows={2}
            value={curator}
            onChange={(e) => setCurator(e.target.value)}
            aria-label="Стиль общения куратора"
          />
        </Field>
        <Field
          label="Агенты задач"
          hint={live.agents ? `пусто — как у куратора; сейчас: «${live.agents}»` : 'пусто — как у куратора'}
          wide
        >
          <textarea
            rows={2}
            value={agents}
            onChange={(e) => setAgents(e.target.value)}
            aria-label="Стиль общения агентов задач"
          />
        </Field>
        <Field
          label="По умолчанию для всех проектов: куратор"
          hint="если у проекта стиль не задан"
          wide
        >
          <textarea
            rows={2}
            value={gCurator}
            onChange={(e) => setGCurator(e.target.value)}
            aria-label="Общий стиль общения куратора"
          />
        </Field>
        <Field
          label="По умолчанию для всех проектов: агенты"
          hint="пусто — как у куратора"
          wide
        >
          <textarea
            rows={2}
            value={gAgents}
            onChange={(e) => setGAgents(e.target.value)}
            aria-label="Общий стиль общения агентов задач"
          />
        </Field>
      </div>
      <div className="row-actions">
        <button
          className="btn primary"
          disabled={busy}
          onClick={() => void save()}
        >
          Сохранить
        </button>
      </div>
    </section>
  );
}
