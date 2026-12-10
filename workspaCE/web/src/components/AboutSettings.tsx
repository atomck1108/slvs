import { useApi } from '../api.ts';
import { buildLabel, PROBLEMS_TEXT as T } from '../problemsText.ts';
import { ReportProblemButton } from './ReportProblem.tsx';
import { CheckUpdatesButton } from './UpdateBanner.tsx';

interface About {
  version: string;
  os: string;
  arch: string;
  build: string;
  repo: string | null;
}

/** «Настройки → О программе»: версия, сборка, проверка обновлений и «Сообщить о проблеме». */
export function AboutSettings() {
  const about = useApi<About>('/api/problems/about').data;
  return (
    <section className="card about-card">
      <h2 className="card-title">{T.aboutTitle}</h2>
      {about && (
        <dl className="about-list">
          <dt>{T.aboutVersion}</dt>
          <dd>S.L.V.S. {about.version}</dd>
          <dt>{T.aboutBuild}</dt>
          <dd>{buildLabel(about.build)}</dd>
          <dt>{T.aboutSystem}</dt>
          <dd>
            {about.os} {about.arch}
          </dd>
        </dl>
      )}
      <p>
        <CheckUpdatesButton />
      </p>
      <p className="muted small">{T.aboutReportHint}</p>
      <ReportProblemButton />
    </section>
  );
}
