// Настройки → «Траты»: траты всего приложения за период — итог, экономия кэша, графики по дням,
// доли проектов и моделей, таблицы (`GET /api/spend`, `board/spend.rs`).
import { Fragment, useEffect, useRef, useState } from 'react';
import { useApi } from '../api.ts';
import { formatTokens } from '../format.ts';
import { fmtDate, t } from '../i18n/index.ts';
import {
  labelStep,
  niceMax,
  OTHER,
  percent,
  PERIODS,
  rub,
  stackOf,
  stackSeries,
  usd,
  usdTick,
  type Money,
  type Series,
  type Spend,
} from '../spend.ts';
import './SpendView.css';

/** Цвет ряда по месту в стопке (`--sp-1…7`), «Прочее» — серый. */
function color(series: Series[], key: string): string {
  if (key === OTHER) return 'var(--sp-other)';
  const i = series.findIndex((s) => s.key === key);
  return `var(--sp-${(i % 7) + 1})`;
}

/** Ширина элемента (для SVG в пикселях, без растягивания подписей). */
function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number] {
  const ref = useRef<T>(null);
  const [w, setW] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const ro = new ResizeObserver(() => setW(el.clientWidth));
    ro.observe(el);
    setW(el.clientWidth);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

/** Прямоугольник со скруглённым верхом (конец столбика), низ — на оси. */
function barPath(x: number, y: number, w: number, h: number, r: number): string {
  const rr = Math.max(0, Math.min(r, w / 2, h));
  return `M${x},${y + h}V${y + rr}Q${x},${y} ${x + rr},${y}H${x + w - rr}Q${x + w},${y} ${x + w},${y + rr}V${y + h}Z`;
}

/** Столбик вниз от нуля: скруглён снизу. */
function barDownPath(x: number, y: number, w: number, h: number, r: number): string {
  const rr = Math.max(0, Math.min(r, w / 2, h));
  return `M${x},${y}V${y + h - rr}Q${x},${y + h} ${x + rr},${y + h}H${x + w - rr}Q${x + w},${y + h} ${x + w},${y + h - rr}V${y}Z`;
}

const H = 190;
const PAD = { l: 52, r: 8, t: 8, b: 22 };

interface Column {
  label: string;
  /** Отрезки снизу вверх (стопка) или рядом (группа). */
  parts: { key: string; value: number }[];
  tip: { key: string; label: string; value: number }[];
  total: string;
}

/** Столбчатый график: стопка (`stacked`) или группа рядом; ось одна, $. Наведение — подсказка с точными суммами. */
function BarChart({ columns, series, stacked, aria }: { columns: Column[]; series: Series[]; stacked: boolean; aria: string }) {
  const [ref, width] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<number | null>(null);
  const n = columns.length;
  const sums = columns.map((c) => (stacked ? c.parts.reduce((a, p) => a + p.value, 0) : Math.max(0, ...c.parts.map((p) => p.value))));
  const mins = columns.map((c) => (stacked ? 0 : Math.min(0, ...c.parts.map((p) => p.value))));
  const top = niceMax(Math.max(0, ...sums));
  const low = Math.min(0, ...mins) < 0 ? -niceMax(-Math.min(...mins)) : 0;
  const plotW = Math.max(0, width - PAD.l - PAD.r);
  const plotH = H - PAD.t - PAD.b;
  const y = (v: number) => PAD.t + ((top - v) / (top - low)) * plotH;
  const band = n > 0 ? plotW / n : 0;
  const groupW = Math.min(stacked ? 28 : 34, Math.max(2, band * 0.72));
  const each = stacked ? groupW : Math.max(1, (groupW - 2) / Math.max(1, series.length));
  const step = labelStep(n, plotW);
  const ticks = low < 0 ? [low, 0, top / 2, top] : [0, top / 2, top];
  const hc = hover !== null ? columns[hover] : null;
  // Скругление конца столбика задаёт тема (`--sp-bar-r`: у «Пульта» 0 — квадратные столбики).
  const rv = ref.current ? parseFloat(getComputedStyle(ref.current).getPropertyValue('--sp-bar-r')) : NaN;
  const r = Number.isFinite(rv) ? rv : 4;
  const base = PAD.t + plotH;
  return (
    <div
      className="sp-chart"
      ref={ref}
      onMouseLeave={() => setHover(null)}
    >
      {width > 0 && (
        <svg
          width={width}
          height={H}
          role="img"
          aria-label={aria}
        >
          {/* Вертикальные направляющие и линейка делений под графиком — видны только в теме «Пульт» (SpendView.css). */}
          {columns.map((_, i) => {
            const cx = PAD.l + i * band + band / 2;
            const major = i % step === 0;
            return (
              <g key={`r${i}`}>
                {major && (
                  <line
                    x1={cx}
                    x2={cx}
                    y1={PAD.t}
                    y2={base}
                    className="sp-vguide"
                  />
                )}
                <line
                  x1={cx}
                  x2={cx}
                  y1={base + 1}
                  y2={base + (major ? 6 : 3)}
                  className="sp-xtick"
                />
              </g>
            );
          })}
          {ticks.map((tk) => (
            <g key={tk}>
              <line
                x1={PAD.l}
                x2={width - PAD.r}
                y1={y(tk)}
                y2={y(tk)}
                className={tk === 0 ? 'sp-axis' : 'sp-grid'}
              />
              <text
                x={PAD.l - 6}
                y={y(tk) + 4}
                className="sp-tick"
                textAnchor="end"
              >
                {usdTick(tk)}
              </text>
            </g>
          ))}
          {columns.map((c, i) => {
            const x0 = PAD.l + i * band + (band - groupW) / 2;
            let acc = 0;
            return (
              <g
                key={i}
                className={hover !== null && hover !== i ? 'sp-dim' : undefined}
              >
                {c.parts.map((p, j) => {
                  if (stacked) {
                    const y1 = y(acc + p.value);
                    const h = y(acc) - y1;
                    acc += p.value;
                    const last = j === c.parts.length - 1;
                    // Зазор 2px между отрезками стопки — цветом фона.
                    const hh = Math.max(0, h - (j > 0 ? 2 : 0));
                    return (
                      <path
                        key={p.key}
                        className="sp-bar"
                        d={last ? barPath(x0, y1, groupW, hh, r) : `M${x0},${y1}h${groupW}v${hh}h${-groupW}Z`}
                        fill={color(series, p.key)}
                      />
                    );
                  }
                  const k = series.findIndex((s) => s.key === p.key);
                  const x = x0 + k * (each + 2);
                  const v = p.value;
                  return v >= 0 ? (
                    <path
                      key={p.key}
                      className="sp-bar"
                      d={barPath(x, y(v), each, y(0) - y(v), r)}
                      fill={color(series, p.key)}
                    />
                  ) : (
                    <path
                      key={p.key}
                      className="sp-bar down"
                      d={barDownPath(x, y(0), each, y(v) - y(0), r)}
                      fill={color(series, p.key)}
                    />
                  );
                })}
                {i % step === 0 && (
                  <text
                    x={PAD.l + i * band + band / 2}
                    y={H - 6}
                    className="sp-tick"
                    textAnchor="middle"
                  >
                    {c.label}
                  </text>
                )}
                <rect
                  x={PAD.l + i * band}
                  y={PAD.t}
                  width={band}
                  height={plotH}
                  fill="transparent"
                  onMouseEnter={() => setHover(i)}
                  onFocus={() => setHover(i)}
                />
              </g>
            );
          })}
        </svg>
      )}
      {hc && hover !== null && (
        <div
          className="sp-tip"
          style={{ left: Math.min(Math.max(PAD.l + hover * band + band / 2, 90), Math.max(90, width - 90)) }}
        >
          <b>{hc.label}</b> · {hc.total}
          {hc.tip.map((row) => (
            <div
              key={row.key}
              className="sp-tip-row"
            >
              <i style={{ background: color(series, row.key) }} />
              <span>{row.label}</span>
              <b>{usd(row.value)}</b>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function Legend({ series }: { series: Series[] }) {
  if (series.length < 2) return null;
  return (
    <div className="sp-legend small">
      {series.map((s) => (
        <span key={s.key}>
          <i style={{ background: color(series, s.key) }} />
          {s.label}
        </span>
      ))}
    </div>
  );
}

/** Доли проектов или моделей в тратах за период: горизонтальные полосы. */
function ShareBars({ rows, total, series }: { rows: { key: string; label: string; cost: number }[]; total: number; series: Series[] }) {
  const max = Math.max(0, ...rows.map((r) => r.cost));
  if (max <= 0) return <p className="muted small">{t('stats.spend.noPriced')}</p>;
  return (
    <div className="sp-share">
      {rows
        .filter((r) => r.cost > 0)
        .map((r) => (
          <div
            key={r.key}
            className="sp-share-row"
            title={`${r.label}: ${usd(r.cost)} (${percent(r.cost / total)})`}
          >
            <span className="sp-share-name">{r.label}</span>
            <span className="sp-share-track">
              <span
                className="sp-share-bar"
                style={{
                  width: `${Math.max(1, (r.cost / max) * 100)}%`,
                  background: series.some((s) => s.key === r.key) ? color(series, r.key) : 'var(--sp-other)',
                }}
              />
            </span>
            <span className="sp-share-val">
              {usd(r.cost)} <span className="muted">{percent(r.cost / total)}</span>
            </span>
          </div>
        ))}
    </div>
  );
}

/** Строка «без цены» и «экономия не посчитана» — честно, не нулём. */
function Unpriced({ m }: { m: Money }) {
  return (
    <>
      {m.unpricedTurns > 0 && (
        <div className="sp-warn small">
          {t('stats.spend.unpriced', { tokens: formatTokens(m.unpricedTokens), turns: t('stats.spend.turns', { n: m.unpricedTurns }) })}
        </div>
      )}
      {m.unsavedTurns > m.unpricedTurns && (
        <div className="muted small">
          {t('stats.spend.unsaved', { tokens: formatTokens(m.unsavedTokens), turns: t('stats.spend.turns', { n: m.unsavedTurns }) })}
        </div>
      )}
    </>
  );
}

function Rub({ n, rate }: { n: number; rate: number | null }) {
  const r = rub(n, rate);
  return r ? <span className="muted small sp-rub">{r}</span> : null;
}

export function SpendView() {
  const [days, setDays] = useState(7);
  const [by, setBy] = useState<'project' | 'model'>('project');
  const [open, setOpen] = useState<string | null>(null);
  const res = useApi<Spend>(`/api/spend?days=${days}`);
  const s = res.data;
  const rate = s?.usdRub ?? null;

  const projectSeries = s ? stackSeries(s.projects.map((p) => ({ key: p.pid, label: p.name, cost: p.cost }))) : [];
  const modelSeries = s ? stackSeries(s.models.map((m) => ({ key: m.model, label: m.model, cost: m.cost }))) : [];
  const stackSer = by === 'project' ? projectSeries : modelSeries;
  const names: Record<string, string> = {};
  for (const p of s?.projects ?? []) names[p.pid] = p.name;
  const nameOf = (k: string) => (k === OTHER ? t('stats.spend.other') : by === 'project' ? (names[k] ?? k) : k);

  const spendCols: Column[] = (s?.series ?? []).map((b) => {
    const values = by === 'project' ? b.byProject : b.byModel;
    const parts = stackOf(values, stackSer);
    return {
      label: b.label,
      parts,
      total: usd(b.cost),
      tip: [...parts].reverse().map((p) => ({ key: p.key, label: nameOf(p.key), value: p.value })),
    };
  });
  const pairSer: Series[] = [
    { key: 'cost', label: t('stats.spend.spent') },
    { key: 'saving', label: t('stats.spend.cacheSaved') },
  ];
  const pairCols: Column[] = (s?.series ?? []).map((b) => ({
    label: b.label,
    parts: [
      { key: 'cost', value: b.cost },
      { key: 'saving', value: b.saving },
    ],
    total: t('stats.spend.withoutCache', { sum: usd(b.cost + b.saving) }),
    tip: [
      { key: 'cost', label: t('stats.spend.spent'), value: b.cost },
      { key: 'saving', label: t('stats.spend.cacheSaved'), value: b.saving },
    ],
  }));

  return (
    <section className="card sp-card">
      <div className="sp-head">
        <h2>{t('stats.spend.title')}</h2>
        <div
          className="sp-periods"
          role="tablist"
        >
          {PERIODS.map((p) => (
            <button
              key={p.days}
              role="tab"
              aria-selected={p.days === days}
              className={p.days === days ? 'on' : ''}
              onClick={() => setDays(p.days)}
            >
              {p.label}
            </button>
          ))}
        </div>
      </div>
      <p className="muted small">
        {t('stats.spend.intro')}
      </p>
      {res.error && <div className="banner error">{res.error}</div>}
      {s && s.total.turns === 0 && <p className="muted">{t('stats.spend.noTurns')}</p>}
      {s && s.total.turns > 0 && (
        <>
          <div className="sp-tiles">
            <div className="sp-tile">
              <span className="muted small">{t('stats.spend.spent')}</span>
              <b className="sp-big">{usd(s.total.cost)}</b>
              <Rub
                n={s.total.cost}
                rate={rate}
              />
              <span className="muted small">
                {t('stats.spend.turns', { n: s.total.turns })} · {t('stats.spend.tokensN', { n: formatTokens(s.total.tokens) })}
              </span>
            </div>
            <div className="sp-tile">
              <span className="muted small">{t('stats.spend.promptCacheSaved')}</span>
              <b className="sp-big">{usd(s.total.saving)}</b>
              <Rub
                n={s.total.saving}
                rate={rate}
              />
              <span
                className="muted small"
                title={t('stats.spend.savingTip')}
              >
                {t('stats.spend.savingShare', { pct: percent(s.total.savingShare), sum: usd(s.total.noCache) })}
              </span>
            </div>
          </div>
          <Unpriced m={s.total} />

          <div className="sp-h">
            <h3>{s.hourly ? t('stats.spend.byHour') : t('stats.spend.byDay')}</h3>
            <div className="sp-periods small">
              <button
                className={by === 'project' ? 'on' : ''}
                onClick={() => setBy('project')}
              >
                {t('stats.spend.byProjects')}
              </button>
              <button
                className={by === 'model' ? 'on' : ''}
                onClick={() => setBy('model')}
              >
                {t('stats.spend.byModels')}
              </button>
            </div>
          </div>
          <BarChart
            columns={spendCols}
            series={stackSer}
            stacked
            aria={t('stats.spend.chartAria', { by: s.hourly ? t('stats.spend.hours') : t('stats.spend.days'), group: by === 'project' ? t('stats.spend.byProjects') : t('stats.spend.byModels') })}
          />
          <Legend series={stackSer.map((x) => ({ key: x.key, label: nameOf(x.key) }))} />

          <div className="sp-h">
            <h3>{s.hourly ? t('stats.spend.cacheByHour') : t('stats.spend.cacheByDay')}</h3>
            <span className="muted small">
              {t('stats.spend.forPeriod', { sum: usd(s.total.saving) })} · {percent(s.total.savingShare)}
            </span>
          </div>
          <BarChart
            columns={pairCols}
            series={pairSer}
            stacked={false}
            aria={t('stats.spend.pairAria')}
          />
          <Legend series={pairSer} />

          <div className="sp-two">
            <div>
              <h3 className="sp-h3">{t('stats.spend.projectShare')}</h3>
              <ShareBars
                rows={s.projects.map((p) => ({ key: p.pid, label: p.name, cost: p.cost }))}
                total={s.total.cost}
                series={projectSeries}
              />
            </div>
            <div>
              <h3 className="sp-h3">{t('stats.spend.modelShare')}</h3>
              <ShareBars
                rows={s.models.map((m) => ({ key: m.model, label: m.model, cost: m.cost }))}
                total={s.total.cost}
                series={modelSeries}
              />
            </div>
          </div>

          <h3 className="sp-h3">{t('stats.spend.tableProjects')}</h3>
          <div className="sp-scroll">
            <table className="sp-table small">
              <thead>
                <tr>
                  <th>{t('stats.spend.col.project')}</th>
                  <th>{t('stats.spend.spent')}</th>
                  <th>{t('stats.spend.col.cacheSaving')}</th>
                  <th title={t('stats.spend.col.shareTip')}>%</th>
                  <th>{t('stats.spend.col.tokens')}</th>
                  <th>{t('stats.spend.col.turns')}</th>
                </tr>
              </thead>
              <tbody>
                {s.projects.map((p) => (
                  <Fragment key={p.pid}>
                    <tr
                      className="sp-row"
                      onClick={() => setOpen(open === p.pid ? null : p.pid)}
                      title={t('stats.spend.rowTip')}
                    >
                      <td>
                        <span className="sp-caret">{open === p.pid ? '▾' : '▸'}</span> {p.name}
                      </td>
                      <td>
                        {usd(p.cost)}{' '}
                        <Rub
                          n={p.cost}
                          rate={rate}
                        />
                      </td>
                      <td>{usd(p.saving)}</td>
                      <td>{percent(p.savingShare)}</td>
                      <td>{formatTokens(p.tokens)}</td>
                      <td>{p.turns}</td>
                    </tr>
                    {open === p.pid &&
                      p.parts.map((part) => (
                        <tr
                          key={part.key}
                          className="sp-sub"
                        >
                          <td>
                            {part.label}
                            {part.unpricedTurns > 0 && <span className="sp-warn"> · {t('stats.spend.unpricedShort', { tokens: formatTokens(part.unpricedTokens) })}</span>}
                          </td>
                          <td>{usd(part.cost)}</td>
                          <td>{usd(part.saving)}</td>
                          <td>{percent(part.savingShare)}</td>
                          <td>{formatTokens(part.tokens)}</td>
                          <td>{part.turns}</td>
                        </tr>
                      ))}
                  </Fragment>
                ))}
              </tbody>
            </table>
          </div>

          <h3 className="sp-h3">{t('stats.spend.tableModels')}</h3>
          <div className="sp-scroll">
            <table className="sp-table small">
              <thead>
                <tr>
                  <th>{t('stats.spend.col.model')}</th>
                  <th>{t('stats.spend.spent')}</th>
                  <th>{t('stats.spend.col.cacheSaving')}</th>
                  <th>%</th>
                  <th>{t('stats.spend.col.tokens')}</th>
                  <th>{t('stats.spend.col.turns')}</th>
                </tr>
              </thead>
              <tbody>
                {s.models.map((m) => (
                  <tr key={m.model}>
                    <td>
                      {m.model}
                      {m.unpricedTurns > 0 && <span className="sp-warn"> · {t('stats.spend.noPrice')}</span>}
                    </td>
                    <td>{m.unpricedTurns === m.turns ? '—' : usd(m.cost)}</td>
                    <td>{m.unsavedTurns === m.turns ? '—' : usd(m.saving)}</td>
                    <td>{percent(m.savingShare)}</td>
                    <td>{formatTokens(m.tokens)}</td>
                    <td>{m.turns}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
      {s && (
        <div className="sp-notes muted small">
          <b>{t('stats.spend.notCounted')}</b>
          <ul>
            <li>
              {t('stats.spend.note1', { since: s.otherSince ? t('stats.spend.sinceDate', { date: fmtDate(s.otherSince, { year: 'numeric', month: '2-digit', day: '2-digit' }) }) : t('stats.spend.sinceVersion') })}
            </li>
            <li>{t('stats.spend.note2')}</li>
            <li>{t('stats.spend.note3', { n: s.keepDays })}</li>
          </ul>
        </div>
      )}
    </section>
  );
}
