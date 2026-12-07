import { useEffect, useState } from 'react';
import type { ProjectSettings, SettingsInfo } from '../../../shared/types.ts';
import { api, errorText, useApi } from '../api.ts';
import { useBothub, useDesk } from '../desk.ts';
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

const SRC: Record<string, string> = { anthropic: 'прайс Anthropic', owner: 'владелец' };
const COLS: { key: 'input' | 'output' | 'cacheRead' | 'cacheWrite'; label: string }[] = [
  { key: 'input', label: 'Вход' },
  { key: 'output', label: 'Выход' },
  { key: 'cacheRead', label: 'Кэш: чтение' },
  { key: 'cacheWrite', label: 'Кэш: запись' },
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
  if (!s) return <div className="page-loading">{res.error ?? 'Загружаю цены…'}</div>;

  const setPrice = (i: number, p: Partial<Price>) => setS({ ...s, prices: s.prices.map((x, j) => (j === i ? { ...x, ...p, source: 'owner' } : x)) });
  const save = async (next: Settings) => {
    setBusy(true);
    try {
      const r = await api<{ settings: Settings }>('/api/cost/settings', { method: 'PUT', json: next });
      setS(r.settings);
      notify('Цены сохранены — расходы пересчитаны', 'ok');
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
        <h2>Цены моделей</h2>
        <p className="muted small">
          $ за 1 млн токенов. Модель — точный id (маршрут вроде <code>{bothub ? 'bothub/' : 'cursor/'}</code>, <code>[1m]</code> и дата снимка не мешают) или шаблон со
          звёздочкой: <code>*sonnet*</code> — всё семейство. Сначала точный id, потом самый узкий шаблон, потом цена по умолчанию. Правка
          пересчитывает и прошлые ходы{bothub ? '; настоящая стоимость BotHub остаётся «точно»' : ''}.
        </p>
        <div className="prices-scroll">
          <table className="prices-table">
            <thead>
              <tr>
                <th>Модель</th>
                {COLS.map((c) => (
                  <th key={c.key}>{c.label}</th>
                ))}
                <th>Откуда</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {s.prices.map((p, i) => (
                <tr key={i}>
                  <td className="pm">
                    <input
                      value={p.model}
                      aria-label="Модель"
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
                      title="Убрать"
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
            + Модель
          </button>
          <button
            className="btn ghost small"
            onClick={() => res.data && setS({ ...s, prices: res.data.seed })}
          >
            Цены Anthropic по умолчанию
          </button>
        </div>

        <h3>По умолчанию — для моделей без цены</h3>
        <Toggle
          checked={def !== null}
          onChange={(v) => setS({ ...s, defaultPrice: v ? { model: '', input: 3, output: 15, cacheRead: 0.3, cacheWrite: 3.75, source: 'owner' } : null })}
          label="Считать неизвестные модели по этой цене"
          hint={bothub ? 'выключено — у них «—» (кроме настоящей стоимости BotHub)' : 'выключено — у них «—»'}
        />
        {def && (
          <div className="prices-grid">
            {COLS.map((c) => (
              <Field
                key={c.key}
                label={`${c.label}, $`}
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

        <h3>Валюта, кэш, отчёт</h3>
        <div className="prices-grid">
          <Field
            label="Курс ₽ за $"
            hint="пусто — только $"
          >
            <input
              type="number"
              min="0"
              step="0.1"
              placeholder="не задан"
              value={s.usdRub ?? ''}
              onChange={(e) => setS({ ...s, usdRub: e.target.value.trim() ? num(e.target.value) : null })}
            />
          </Field>
          <Field
            label="Кэш промптов: порог, %"
            hint="ниже — предупреждение"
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
            label="Не раньше ходов"
            hint="и по последним N"
          >
            <input
              type="number"
              min="1"
              value={s.cache.minTurns}
              onChange={(e) => setS({ ...s, cache: { ...s.cache, minTurns: Math.max(1, Math.round(num(e.target.value))) } })}
            />
          </Field>
          <Field
            label="Окно, ходов"
            hint="последние ходы сессии"
          >
            <input
              type="number"
              min="1"
              value={s.cache.window}
              onChange={(e) => setS({ ...s, cache: { ...s.cache, window: Math.max(1, Math.round(num(e.target.value))) } })}
            />
          </Field>
          <Field
            label="Отчёт за сутки в"
            hint="местное время"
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
          label="Присылать отчёт за сутки"
          hint="карточка в «Ждут решения» и push на телефон; история — на странице «Лимиты»"
        />
        <div className="row-actions">
          <button
            className="btn primary"
            disabled={busy}
            onClick={() => void save(s)}
          >
            Сохранить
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
      notify('Бюджет задач сохранён', 'ok');
    } catch (e) {
      notify(errorText(e), 'error');
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="card">
      <h2>Бюджет задач</h2>
      <p className="muted small">
        Расход задачи — по «Ценам моделей». На пороге заметки куратор и агент узнают остаток; на пороге паузы задача встаёт между ходами, вам —
        карточка «продолжить / остановить». Без бюджета ничего не происходит.
      </p>
      <div className="prices-grid">
        <Field
          label="Бюджет новой задачи, $"
          hint="пусто — без бюджета"
        >
          <input
            type="number"
            min="0"
            step="0.5"
            placeholder="без бюджета"
            value={def}
            onChange={(e) => setDef(e.target.value)}
          />
        </Field>
        <Field label="Заметка на, %">
          <input
            type="number"
            min="1"
            value={warn}
            onChange={(e) => setWarn(e.target.value)}
          />
        </Field>
        <Field label="Пауза на, %">
          <input
            type="number"
            min="1"
            value={pause}
            onChange={(e) => setPause(e.target.value)}
          />
        </Field>
        <Field
          label="Куратор поднимает сам до +%"
          hint="0 — только владелец"
        >
          <input
            type="number"
            min="0"
            value={pct}
            onChange={(e) => setPct(e.target.value)}
          />
        </Field>
        <Field label="…раз на задачу">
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
          Сохранить
        </button>
      </div>
    </section>
  );
}
