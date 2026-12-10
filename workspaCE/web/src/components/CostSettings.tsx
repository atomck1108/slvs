import { useEffect, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useBothub, useDesk } from '../desk.ts';
import { t, tMap } from '../i18n/index.ts';
import { Field, Toggle } from './SettingsView.tsx';
import './Budget.css';

/**
 * «Цены моделей» (`board/prices.rs`, `DATA_DIR/cost-settings.json`): цены за 1 млн токенов в $ —
 * точный id или шаблон со `*` (семейство), цена неизвестной модели, курс ₽, порог кэша промптов,
 * отчёт за сутки. Действует сразу и пересчитывает историю (настоящая стоимость BotHub — как была).
 */

interface Price {
  model: string;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  source: string;
  note?: string;
}

interface Settings {
  prices: Price[];
  defaultPrice: Price | null;
  usdRub: number | null;
  cache: { threshold: number; minTurns: number; window: number };
  digest: { enabled: boolean; time: string };
}

const SRC: Record<string, string> = tMap({ anthropic: 'stats.prices.src.anthropic', owner: 'stats.prices.src.owner' });
const COLS: { key: 'input' | 'output' | 'cacheRead' | 'cacheWrite'; label: string }[] = [
  { key: 'input', get label() { return t('stats.prices.col.input'); } },
  { key: 'output', get label() { return t('stats.prices.col.output'); } },
  { key: 'cacheRead', get label() { return t('stats.prices.col.cacheRead'); } },
  { key: 'cacheWrite', get label() { return t('stats.prices.col.cacheWrite'); } },
];

const num = (s: string): number => {
  const n = Number(s.replace(',', '.'));
  return Number.isFinite(n) ? n : 0;
};

export function CostSettingsCard() {
  const res = useApi<{ settings: Settings; seed: Price[] }>('/api/cost/settings');
  const { notify } = useDesk();
  const bothub = useBothub();
  const [s, setS] = useState<Settings | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (res.data) setS(res.data.settings);
  }, [res.data]);
  if (!s) return <div className="page-loading">{res.error ?? t('stats.prices.loading')}</div>;

  const setPrice = (i: number, p: Partial<Price>) => setS({ ...s, prices: s.prices.map((x, j) => (j === i ? { ...x, ...p, source: 'owner' } : x)) });
  const save = async (next: Settings) => {
    setBusy(true);
    try {
      const r = await api<{ settings: Settings }>('/api/cost/settings', { method: 'PUT', json: next });
      setS(r.settings);
      notify(t('stats.prices.saved'), 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  const def = s.defaultPrice;
  return (
    <>
      <section className="card cost-card">
        <h2>{t('stats.prices.title')}</h2>
        <p className="muted small">
          {t('stats.prices.intro1')} <code>{bothub ? 'bothub/' : 'cursor/'}</code>, <code>[1m]</code> {t('stats.prices.intro2')} <code>*sonnet*</code>{' '}
          {t('stats.prices.intro3')}
          {bothub ? t('stats.prices.introBothub') : ''}.
        </p>
        <div className="prices-scroll">
          <table className="prices-table">
            <thead>
              <tr>
                <th>{t('stats.prices.col.model')}</th>
                {COLS.map((c) => (
                  <th key={c.key}>{c.label}</th>
                ))}
                <th>{t('stats.prices.col.source')}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {s.prices.map((p, i) => (
                <tr key={i}>
                  <td className="pm">
                    <input
                      value={p.model}
                      aria-label={t('stats.prices.col.model')}
                      onChange={(e) => setPrice(i, { model: e.target.value })}
                    />
                  </td>
                  {COLS.map((c) => (
                    <td key={c.key}>
                      <input
                        type="number"
                        min="0"
                        step="0.01"
                        aria-label={c.label}
                        value={p[c.key]}
                        onChange={(e) => setPrice(i, { [c.key]: num(e.target.value) })}
                      />
                    </td>
                  ))}
                  <td className="prices-src">
                    {SRC[p.source] ?? p.source}
                    {p.note ? ` · ${p.note}` : ''}
                  </td>
                  <td>
                    <button
                      className="btn ghost small"
                      title={t('stats.prices.remove')}
                      onClick={() => setS({ ...s, prices: s.prices.filter((_, j) => j !== i) })}
                    >
                      ×
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <div className="row-actions">
          <button
            className="btn small"
            onClick={() => setS({ ...s, prices: [...s.prices, { model: '', input: 0, output: 0, cacheRead: 0, cacheWrite: 0, source: 'owner' }] })}
          >
            {t('stats.prices.addModel')}
          </button>
          <button
            className="btn ghost small"
            onClick={() => res.data && setS({ ...s, prices: res.data.seed })}
          >
            {t('stats.prices.resetSeed')}
          </button>
        </div>

        <h3>{t('stats.prices.defaultTitle')}</h3>
        <Toggle
          checked={def !== null}
          onChange={(v) => setS({ ...s, defaultPrice: v ? { model: '', input: 3, output: 15, cacheRead: 0.3, cacheWrite: 3.75, source: 'owner' } : null })}
          label={t('stats.prices.defaultLabel')}
          hint={bothub ? t('stats.prices.defaultHintBothub') : t('stats.prices.defaultHint')}
        />
        {def && (
          <div className="prices-grid">
            {COLS.map((c) => (
              <Field
                key={c.key}
                label={t('stats.prices.colUsd', { col: c.label })}
              >
                <input
                  type="number"
                  min="0"
                  step="0.01"
                  value={def[c.key]}
                  onChange={(e) => setS({ ...s, defaultPrice: { ...def, [c.key]: num(e.target.value), source: 'owner' } })}
                />
              </Field>
            ))}
          </div>
        )}

        <h3>{t('stats.prices.currencyTitle')}</h3>
        <div className="prices-grid">
          <Field
            label={t('stats.prices.rate')}
            hint={t('stats.prices.rateHint')}
          >
            <input
              type="number"
              min="0"
              step="0.1"
              placeholder={t('stats.prices.notSet')}
              value={s.usdRub ?? ''}
              onChange={(e) => setS({ ...s, usdRub: e.target.value.trim() ? num(e.target.value) : null })}
            />
          </Field>
          <Field
            label={t('stats.prices.threshold')}
            hint={t('stats.prices.thresholdHint')}
          >
            <input
              type="number"
              min="0"
              max="100"
              value={Math.round(s.cache.threshold * 100)}
              onChange={(e) => setS({ ...s, cache: { ...s.cache, threshold: num(e.target.value) / 100 } })}
            />
          </Field>
          <Field
            label={t('stats.prices.minTurns')}
            hint={t('stats.prices.minTurnsHint')}
          >
            <input
              type="number"
              min="1"
              value={s.cache.minTurns}
              onChange={(e) => setS({ ...s, cache: { ...s.cache, minTurns: Math.max(1, Math.round(num(e.target.value))) } })}
            />
          </Field>
          <Field
            label={t('stats.prices.window')}
            hint={t('stats.prices.windowHint')}
          >
            <input
              type="number"
              min="1"
              value={s.cache.window}
              onChange={(e) => setS({ ...s, cache: { ...s.cache, window: Math.max(1, Math.round(num(e.target.value))) } })}
            />
          </Field>
          <Field
            label={t('stats.prices.digestAt')}
            hint={t('stats.prices.digestAtHint')}
          >
            <input
              type="time"
              value={s.digest.time}
              onChange={(e) => setS({ ...s, digest: { ...s.digest, time: e.target.value } })}
            />
          </Field>
        </div>
        <Toggle
          checked={s.digest.enabled}
          onChange={(v) => setS({ ...s, digest: { ...s.digest, enabled: v } })}
          label={t('stats.prices.digestSend')}
          hint={t('stats.prices.digestSendHint')}
        />
        <div className="row-actions">
          <button
            className="btn primary"
            disabled={busy}
            onClick={() => void save(s)}
          >
            {t('common.save')}
          </button>
        </div>
      </section>
    </>
  );
}

interface ProjectBudget {
  defaultTask?: number | null;
  warnPct?: number;
  pausePct?: number;
  curatorMayRaiseBudget?: { pct: number; times: number } | false;
}

/**
 * «Бюджет задач» в настройках проекта (`budget` записи проекта, `board/budget.rs`): бюджет новой задачи,
 * пороги заметки и паузы, сколько куратор может поднять сам. Действует сразу.
 */
export function ProjectBudgetCard({ project, onSaved }: { project: ProjectSettings; onSaved: (i: SettingsInfo) => void }) {
  const orig = (project.budget && typeof project.budget === 'object' ? project.budget : {}) as ProjectBudget;
  const raise = orig.curatorMayRaiseBudget === false ? { pct: 0, times: 0 } : (orig.curatorMayRaiseBudget ?? { pct: 50, times: 1 });
  const [def, setDef] = useState(orig.defaultTask != null ? String(orig.defaultTask) : '');
  const [warn, setWarn] = useState(String(orig.warnPct ?? 80));
  const [pause, setPause] = useState(String(orig.pausePct ?? 100));
  const [pct, setPct] = useState(String(raise.pct));
  const [times, setTimes] = useState(String(raise.times));
  const [busy, setBusy] = useState(false);
  const { notify } = useDesk();
  const save = async () => {
    setBusy(true);
    try {
      const budget: ProjectBudget = {
        defaultTask: def.trim() && num(def) > 0 ? num(def) : null,
        warnPct: num(warn) || 80,
        pausePct: num(pause) || 100,
        curatorMayRaiseBudget: num(pct) > 0 && num(times) > 0 ? { pct: num(pct), times: Math.round(num(times)) } : false,
      };
      onSaved(await api<SettingsInfo>(`/api/settings/projects/${project.id}`, { method: 'PUT', json: { budget } }));
      notify(t('stats.prices.budgetSaved'), 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <h2>{t('stats.prices.budgetTitle')}</h2>
      <p className="muted small">
        {t('stats.prices.budgetIntro')}
      </p>
      <div className="prices-grid">
        <Field
          label={t('stats.prices.newTaskBudget')}
          hint={t('stats.prices.newTaskBudgetHint')}
        >
          <input
            type="number"
            min="0"
            step="0.5"
            placeholder={t('stats.budget.noBudget')}
            value={def}
            onChange={(e) => setDef(e.target.value)}
          />
        </Field>
        <Field label={t('stats.prices.notePct')}>
          <input
            type="number"
            min="1"
            value={warn}
            onChange={(e) => setWarn(e.target.value)}
          />
        </Field>
        <Field label={t('stats.prices.pausePct')}>
          <input
            type="number"
            min="1"
            value={pause}
            onChange={(e) => setPause(e.target.value)}
          />
        </Field>
        <Field
          label={t('stats.prices.raisePct')}
          hint={t('stats.prices.raisePctHint')}
        >
          <input
            type="number"
            min="0"
            value={pct}
            onChange={(e) => setPct(e.target.value)}
          />
        </Field>
        <Field label={t('stats.prices.raiseTimes')}>
          <input
            type="number"
            min="0"
            value={times}
            onChange={(e) => setTimes(e.target.value)}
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
