import { useMemo, useState } from 'react';
import type { ProjectSettings, QualityCheckSetting, QualitySettings, QualitySuggestion, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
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
      const t = int(c.timeout);
      if (t) o.timeout = t;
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
      <div className="card-title">Проверка перед слиянием</div>
      <p className="small muted">
        Агент сказал «готово» — до слияния панель сама вливает базовую ветку в ветку задачи, прогоняет проверки в её worktree и, если
        включено, зовёт независимого ревьюера. Не прошло — задача обратно в Running с выводом. Действует сразу, без перезапуска.
        {off && ' Проверок пока нет — не подключено.'}
      </p>
      <div className="quality-rows">
        {d.checks.map((c, i) => (
          <div
            className="quality-row"
            key={i}
          >
            <input
              aria-label="Название"
              placeholder="название"
              value={c.name}
              onChange={(e) => setCheck(i, { name: e.target.value })}
            />
            <input
              className="q-cmd"
              aria-label="Команда"
              placeholder="команда (sh), например cargo test"
              value={c.command}
              onChange={(e) => setCheck(i, { command: e.target.value })}
            />
            <input
              aria-label="Таймаут, с"
              placeholder="900 с"
              inputMode="numeric"
              value={c.timeout}
              onChange={(e) => setCheck(i, { timeout: e.target.value })}
            />
            <input
              className="q-only"
              aria-label="Только если поменялись"
              placeholder="только если поменялись: web/**"
              value={c.onlyIf}
              onChange={(e) => setCheck(i, { onlyIf: e.target.value })}
            />
            <input
              aria-label="Репозиторий"
              placeholder="репозиторий: все"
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
              Убрать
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
            ⚠ «{n}» нестабильна: падала и проходила с повтора {flaky.data?.checks[n]?.count} раз — стоит починить тест.
          </span>
          <button
            type="button"
            className="btn small ghost"
            onClick={() => void resetFlaky(n)}
          >
            Починил — сбросить
          </button>
        </div>
      ))}
      <button
        type="button"
        className="btn small"
        onClick={() => set('checks', [...d.checks, { name: '', command: '', timeout: '', onlyIf: '', repo: '' }])}
      >
        + Проверка
      </button>
      <label className="field wide">
        <span>Известные красные тесты (красные на базе)</span>
        <textarea
          rows={3}
          placeholder="server: src/old.test.ts, **/proxied-fetch*"
          value={d.knownRed}
          onChange={(e) => set('knownRed', e.target.value)}
        />
        <small className="muted">
          Строка на репозиторий: «имя: файлы тестов через запятую» (без имени — для всех). Проверка, упавшая только на них, слияние не держит, новое падение держит; агент видит список в
          сообщении задачи.
        </small>
      </label>
      {sugg.data && !sugg.data.connected && <p className="small muted">У проекта нет своей доски — не подключено.</p>}
      {suggestions.length > 0 && (
        <>
          <p className="small muted">Подсказки по файлам репозитория (сами не включаются):</p>
          <ul className="quality-suggest">
            {suggestions.map((s) => (
              <li key={s.command}>
                <button
                  type="button"
                  className="btn small"
                  onClick={() => set('checks', [...d.checks, { name: s.name, command: s.command, timeout: String(s.timeout), onlyIf: s.onlyIf ?? '', repo: '' }])}
                >
                  Добавить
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
          <summary className="small muted">Проверки из CLAUDE.md (агент и так видит их в Review)</summary>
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
        label="Влить базовую ветку в ветку задачи перед проверками"
        hint="конфликт — агенту, пока у него есть контекст, а не при слиянии"
      />
      <div className="settings-grid">
        <Field
          label="Независимое ревью"
          hint="короткая сессия только на чтение, по возможности на другой модели"
        >
          <select
            value={d.mode}
            onChange={(e) => set('mode', e.target.value as Draft['mode'])}
          >
            <option value="off">Выключено</option>
            <option value="big">Для крупных и чувствительных правок</option>
            <option value="always">Всегда</option>
          </select>
          <ReviewPrecisionHint projectId={project.id} />
        </Field>
        {d.mode !== 'off' && (
          <>
            <Field
              label="Модель ревьюера"
              hint="пусто — другая, чем у агента"
            >
              <input
                value={d.model}
                placeholder="другая, чем у агента"
                onChange={(e) => set('model', e.target.value)}
              />
            </Field>
            <Field
              label="Потолок токенов ревью"
              hint="дальше ревью прерывается и слияние не держит"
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
              label="Крупный дифф, строк"
              hint="больше — ревью"
            >
              <input
                inputMode="numeric"
                value={d.bigLines}
                placeholder="400"
                onChange={(e) => set('bigLines', e.target.value)}
              />
            </Field>
            <Field
              label="Чувствительные пути"
              hint="через запятую: **/migrations/**, *.sql"
            >
              <input
                value={d.sensitive}
                placeholder="не заданы"
                onChange={(e) => set('sensitive', e.target.value)}
              />
            </Field>
          </>
        )}
        <Field
          label="Другая модель после возвратов"
          hint="столько возвратов подряд — перезапуск на другой модели; 0 — никогда"
        >
          <input
            inputMode="numeric"
            value={d.retryAfter}
            placeholder="2"
            onChange={(e) => set('retryAfter', e.target.value)}
          />
        </Field>
        <Field
          label="Возвратов до остановки"
          hint="следующий провал — стоп и сводка куратору"
        >
          <input
            inputMode="numeric"
            value={d.maxReturns}
            placeholder="2"
            onChange={(e) => set('maxReturns', e.target.value)}
          />
        </Field>
        <Field
          label="Повтор упавшей проверки"
          hint="раз на том же коммите; прошла с повтора — «нестабильна»; таймаут — не больше раза; 0 — без повтора"
        >
          <input
            inputMode="numeric"
            value={d.flakyRetries}
            placeholder="1"
            onChange={(e) => set('flakyRetries', e.target.value)}
          />
        </Field>
        <Field
          label="Модели для перезапуска"
          hint="через запятую; пусто — запасные из цепочки задач"
        >
          <input
            value={d.retryModels}
            placeholder="из цепочки задач"
            onChange={(e) => set('retryModels', e.target.value)}
          />
        </Field>
      </div>
      {error && <div className="banner error">{error}</div>}
      <div className="settings-save">
        {saved && !dirty && <span className="small muted">Сохранено · действует сразу</span>}
        <button
          type="button"
          className="btn primary"
          disabled={busy || !dirty}
          onClick={() => void save()}
        >
          {busy ? 'Сохраняю…' : 'Сохранить проверки'}
        </button>
      </div>
      <VisualChecksSettings
        project={project}
        onSaved={onSaved}
      />
    </section>
  );
}
