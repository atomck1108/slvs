import { useMemo, useState } from 'react';
import type { ProjectSettings, QualityCheckSetting, QualitySettings, QualitySuggestion, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { t } from '../i18n/index.ts';
import { Field, Toggle } from './SettingsView.tsx';
import { ReviewPrecisionHint } from './ReviewPrecision.tsx';
import { VisualChecksSettings } from './VisualChecks.tsx';

/**
 * «Проверка перед слиянием» в настройках проекта (`quality` в записи проекта, `board/quality/`):
 * команды проверок, синхронизация с базой, независимое ревью, перезапуск на другой модели.
 * Действует сразу (панель читает настройку на каждом прогоне). Подсказки проверок — по файлам
 * репозиториев (Cargo, package.json, Godot); сами не включаются.
 */

interface Draft {
  checks: { name: string; command: string; timeout: string; onlyIf: string; repo: string }[];
  presync: boolean;
  mode: 'off' | 'big' | 'always';
  bigLines: string;
  sensitive: string;
  model: string;
  maxTokens: string;
  retryAfter: string;
  maxReturns: string;
  retryModels: string;
  flakyRetries: string;
  knownRed: string;
}

const num = (v: unknown): string => (typeof v === 'number' ? String(v) : '');
const csv = (v: unknown): string => (Array.isArray(v) ? v.filter((x) => typeof x === 'string').join(', ') : '');
const list = (s: string): string[] =>
  s
    .split(/[,\n]/)
    .map((x) => x.trim())
    .filter(Boolean);
const int = (s: string): number | undefined => {
  const n = Number.parseInt(s.trim(), 10);
  return Number.isFinite(n) && n >= 0 ? n : undefined;
};

/** `knownRed` строками «репозиторий: тест, тест» (без «репозиторий:» — для всех). */
function knownRedText(v: QualitySettings['knownRed']): string {
  if (Array.isArray(v)) return v.join(', ');
  return Object.entries(v ?? {})
    .map(([repo, tests]) => (repo === '*' ? tests.join(', ') : `${repo}: ${tests.join(', ')}`))
    .join('\n');
}

function knownRedValue(s: string): Record<string, string[]> | undefined {
  const out: Record<string, string[]> = {};
  for (const line of s.split('\n')) {
    const m = /^\s*([\w.-]+)\s*:\s*(.*)$/.exec(line);
    const [repo, rest] = m ? [m[1], m[2]] : ['*', line];
    const tests = list(rest);
    if (tests.length) out[repo] = [...(out[repo] ?? []), ...tests];
  }
  return Object.keys(out).length ? out : undefined;
}

function toDraft(q: QualitySettings): Draft {
  const r = q.independentReview ?? {};
  return {
    checks: (q.checks ?? []).map((c) => ({ name: c.name ?? '', command: c.command ?? '', timeout: num(c.timeout), onlyIf: c.onlyIf ?? '', repo: c.repo ?? '' })),
    presync: q.presync !== false,
    mode: r.mode === 'big' || r.mode === 'always' ? r.mode : 'off',
    bigLines: num(r.bigLines),
    sensitive: csv(r.sensitive),
    model: r.model ?? '',
    maxTokens: num(r.maxTokens),
    retryAfter: num(q.retryOtherModelAfter),
    maxReturns: num(q.maxReturns),
    retryModels: csv(q.retryModels),
    flakyRetries: num(q.flakyRetries),
    knownRed: knownRedText(q.knownRed),
  };
}

function fromDraft(d: Draft, orig: QualitySettings): QualitySettings {
  const checks: QualityCheckSetting[] = d.checks
    .filter((c) => c.command.trim())
    .map((c) => {
      const o: QualityCheckSetting = { name: c.name.trim() || c.command.trim().slice(0, 40), command: c.command.trim() };
      const timeout = int(c.timeout);
      if (timeout) o.timeout = timeout;
      if (c.onlyIf.trim()) o.onlyIf = c.onlyIf.trim();
      if (c.repo.trim()) o.repo = c.repo.trim();
      return o;
    });
  return {
    ...orig,
    checks,
    presync: d.presync,
    independentReview: {
      ...(orig.independentReview ?? {}),
      mode: d.mode,
      bigLines: int(d.bigLines),
      sensitive: list(d.sensitive),
      model: d.model.trim() || undefined,
      maxTokens: int(d.maxTokens),
    },
    retryOtherModelAfter: int(d.retryAfter),
    maxReturns: int(d.maxReturns),
    retryModels: list(d.retryModels),
    flakyRetries: int(d.flakyRetries),
    knownRed: knownRedValue(d.knownRed),
  };
}

export function QualitySettingsCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const orig = useMemo(() => (project.quality && typeof project.quality === 'object' ? (project.quality as QualitySettings) : {}), [project.quality]);
  const [d, setD] = useState<Draft>(() => toDraft(orig));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const sugg = useApi<{ suggestions: QualitySuggestion[]; claudeMd: string[]; connected: boolean }>(`/api/p/${project.id}/board/quality/suggest`);
  const dirty = JSON.stringify(d) !== JSON.stringify(toDraft(orig));
  const set = <K extends keyof Draft>(k: K, v: Draft[K]) => {
    setSaved(false);
    setD((x) => ({ ...x, [k]: v }));
  };
  const setCheck = (i: number, patch: Partial<Draft['checks'][number]>) => set('checks', d.checks.map((c, j) => (j === i ? { ...c, ...patch } : c)));
  const added = new Set(d.checks.map((c) => c.command.trim()));
  const flaky = useApi<{ checks: Record<string, { count: number; lastAt: string; lastTask: string }> }>(`/api/p/${project.id}/board/quality/flaky`);
  const flakyRows = d.checks.map((c) => c.name.trim()).filter((n, i, a) => n && a.indexOf(n) === i && (flaky.data?.checks[n]?.count ?? 0) > 0);
  const resetFlaky = async (name: string) => {
    try {
      await api(`/api/p/${project.id}/board/quality/flaky/reset`, { json: { name } });
      flaky.reload();
    } catch (e) {
      setError(errorText(e));
    }
  };
  const suggestions = (sugg.data?.suggestions ?? []).filter((s) => !added.has(s.command));

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { quality: fromDraft(d, orig) } });
      onSaved(next);
      setSaved(true);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const off = d.checks.length === 0 && d.mode === 'off';
  return (
    <section className="card">
      <div className="card-title">{t('settings.q.title')}</div>
      <p className="small muted">
        {t('settings.q.hint')}
        {off && ` ${t('settings.q.noChecks')}`}
      </p>
      <div className="quality-rows">
        {d.checks.map((c, i) => (
          <div
            className="quality-row"
            key={i}
          >
            <input
              aria-label={t('settings.q.name')}
              placeholder={t('settings.q.namePh')}
              value={c.name}
              onChange={(e) => setCheck(i, { name: e.target.value })}
            />
            <input
              className="q-cmd"
              aria-label={t('settings.q.command')}
              placeholder={t('settings.q.commandPh')}
              value={c.command}
              onChange={(e) => setCheck(i, { command: e.target.value })}
            />
            <input
              aria-label={t('settings.q.timeout')}
              placeholder={t('settings.q.timeoutPh')}
              inputMode="numeric"
              value={c.timeout}
              onChange={(e) => setCheck(i, { timeout: e.target.value })}
            />
            <input
              className="q-only"
              aria-label={t('settings.q.onlyIf')}
              placeholder={t('settings.q.onlyIfPh')}
              value={c.onlyIf}
              onChange={(e) => setCheck(i, { onlyIf: e.target.value })}
            />
            <input
              aria-label={t('settings.q.repo')}
              placeholder={t('settings.q.repoPh')}
              value={c.repo}
              onChange={(e) => setCheck(i, { repo: e.target.value })}
            />
            <button
              type="button"
              className="btn small ghost"
              onClick={() =>
                set(
                  'checks',
                  d.checks.filter((_, j) => j !== i),
                )
              }
            >
              {t('settings.q.remove')}
            </button>
          </div>
        ))}
      </div>
      {flakyRows.map((n) => (
        <div
          className="quality-flaky small"
          key={n}
        >
          <span>
            {t('settings.q.flaky', { name: n, count: flaky.data?.checks[n]?.count ?? 0 })}
          </span>
          <button
            type="button"
            className="btn small ghost"
            onClick={() => void resetFlaky(n)}
          >
            {t('settings.q.flakyReset')}
          </button>
        </div>
      ))}
      <button
        type="button"
        className="btn small"
        onClick={() => set('checks', [...d.checks, { name: '', command: '', timeout: '', onlyIf: '', repo: '' }])}
      >
        {t('settings.q.addCheck')}
      </button>
      <label className="field wide">
        <span>{t('settings.q.knownRed')}</span>
        <textarea
          rows={3}
          placeholder="server: src/old.test.ts, **/proxied-fetch*"
          value={d.knownRed}
          onChange={(e) => set('knownRed', e.target.value)}
        />
        <small className="muted">
          {t('settings.q.knownRedHint')}
        </small>
      </label>
      {sugg.data && !sugg.data.connected && <p className="small muted">{t('settings.q.noBoard')}</p>}
      {suggestions.length > 0 && (
        <>
          <p className="small muted">{t('settings.q.suggest')}</p>
          <ul className="quality-suggest">
            {suggestions.map((s) => (
              <li key={s.command}>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => set('checks', [...d.checks, { name: s.name, command: s.command, timeout: String(s.timeout), onlyIf: s.onlyIf ?? '', repo: '' }])}
                >
                  {t('common.add')}
                </button>
                <code>{s.command}</code>
                <span className="small muted">{s.why}</span>
              </li>
            ))}
          </ul>
        </>
      )}
      {(sugg.data?.claudeMd.length ?? 0) > 0 && (
        <details>
          <summary className="small muted">{t('settings.q.claudeMd')}</summary>
          <ul className="small">
            {sugg.data?.claudeMd.map((l, i) => (
              <li key={i}>{l}</li>
            ))}
          </ul>
        </details>
      )}
      <Toggle
        checked={d.presync}
        onChange={(v) => set('presync', v)}
        label={t('settings.q.presync')}
        hint={t('settings.q.presyncHint')}
      />
      <div className="settings-grid">
        <Field
          label={t('settings.q.review')}
          hint={t('settings.q.reviewHint')}
        >
          <select
            value={d.mode}
            onChange={(e) => set('mode', e.target.value as Draft['mode'])}
          >
            <option value="off">{t('common.off')}</option>
            <option value="big">{t('settings.q.modeBig')}</option>
            <option value="always">{t('settings.q.modeAlways')}</option>
          </select>
          <ReviewPrecisionHint projectId={project.id} />
        </Field>
        {d.mode !== 'off' && (
          <>
            <Field
              label={t('settings.q.model')}
              hint={t('settings.q.modelHint')}
            >
              <input
                value={d.model}
                placeholder={t('settings.q.modelHint')}
                onChange={(e) => set('model', e.target.value)}
              />
            </Field>
            <Field
              label={t('settings.q.maxTokens')}
              hint={t('settings.q.maxTokensHint')}
            >
              <input
                inputMode="numeric"
                value={d.maxTokens}
                placeholder="60000"
                onChange={(e) => set('maxTokens', e.target.value)}
              />
            </Field>
          </>
        )}
        {d.mode === 'big' && (
          <>
            <Field
              label={t('settings.q.bigLines')}
              hint={t('settings.q.bigLinesHint')}
            >
              <input
                inputMode="numeric"
                value={d.bigLines}
                placeholder="400"
                onChange={(e) => set('bigLines', e.target.value)}
              />
            </Field>
            <Field
              label={t('settings.q.sensitive')}
              hint={t('settings.q.sensitiveHint')}
            >
              <input
                value={d.sensitive}
                placeholder={t('settings.q.notSet')}
                onChange={(e) => set('sensitive', e.target.value)}
              />
            </Field>
          </>
        )}
        <Field
          label={t('settings.q.retryAfter')}
          hint={t('settings.q.retryAfterHint')}
        >
          <input
            inputMode="numeric"
            value={d.retryAfter}
            placeholder="2"
            onChange={(e) => set('retryAfter', e.target.value)}
          />
        </Field>
        <Field
          label={t('settings.q.maxReturns')}
          hint={t('settings.q.maxReturnsHint')}
        >
          <input
            inputMode="numeric"
            value={d.maxReturns}
            placeholder="2"
            onChange={(e) => set('maxReturns', e.target.value)}
          />
        </Field>
        <Field
          label={t('settings.q.flakyRetries')}
          hint={t('settings.q.flakyRetriesHint')}
        >
          <input
            inputMode="numeric"
            value={d.flakyRetries}
            placeholder="1"
            onChange={(e) => set('flakyRetries', e.target.value)}
          />
        </Field>
        <Field
          label={t('settings.q.retryModels')}
          hint={t('settings.q.retryModelsHint')}
        >
          <input
            value={d.retryModels}
            placeholder={t('settings.q.retryModelsPh')}
            onChange={(e) => set('retryModels', e.target.value)}
          />
        </Field>
      </div>
      {error && <div className="banner error">{error}</div>}
      <div className="settings-save">
        {saved && !dirty && <span className="small muted">{t('settings.app.saved')}</span>}
        <button
          type="button"
          className="btn primary"
          disabled={busy || !dirty}
          onClick={() => void save()}
        >
          {busy ? t('common.saving') : t('settings.q.save')}
        </button>
      </div>
      <VisualChecksSettings
        project={project}
        onSaved={onSaved}
      />
    </section>
  );
}
