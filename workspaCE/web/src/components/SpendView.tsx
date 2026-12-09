// Настройки → «Траты»: траты всего приложения за период — итог, экономия кэша, графики по дням,
// доли проектов и моделей, таблицы (`GET /api/spend`, `board/spend.rs`).
import { Fragment, useEffect, useRef, useState } from 'react';
import { useApi } from '../api.ts';
import { formatTokens, plural } from '../format.ts';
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
          {ticks.map((t) => (
            <g key={t}>
              <line
                x1={PAD.l}
                x2={width - PAD.r}
                y1={y(t)}
                y2={y(t)}
                className={t === 0 ? 'sp-axis' : 'sp-grid'}
              />
              <text
                x={PAD.l - 6}
                y={y(t) + 4}
                className="sp-tick"
                textAnchor="end"
              >
                {usdTick(t)}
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
                        d={last ? barPath(x0, y1, groupW, hh, 4) : `M${x0},${y1}h${groupW}v${hh}h${-groupW}Z`}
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
                      d={barPath(x, y(v), each, y(0) - y(v), 4)}
                      fill={color(series, p.key)}
                    />
                  ) : (
                    <path
                      key={p.key}
                      d={barDownPath(x, y(0), each, y(v) - y(0), 4)}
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
          {hc.tip.map((t) => (
            <div
              key={t.key}
              className="sp-tip-row"
            >
              <i style={{ background: color(series, t.key) }} />
              <span>{t.label}</span>
              <b>{usd(t.value)}</b>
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
  if (max <= 0) return <p className="muted small">Трат с ценой за срок нет.</p>;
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
          Без цены: {formatTokens(m.unpricedTokens)} токенов ({plural(m.unpricedTurns, 'ход', 'хода', 'ходов')}) — не в итоге. Цену модели можно вписать в «Ценах
          моделей».
        </div>
      )}
      {m.unsavedTurns > m.unpricedTurns && (
        <div className="muted small">
          Экономия кэша не посчитана для {formatTokens(m.unsavedTokens)} токенов ({plural(m.unsavedTurns, 'хода', 'ходов', 'ходов')}): у модели нет цены в
          таблице.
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
  const nameOf = (k: string) => (k === OTHER ? 'Прочее' : by === 'project' ? (names[k] ?? k) : k);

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
    { key: 'cost', label: 'Потрачено' },
    { key: 'saving', label: 'Сэкономил кэш' },
  ];
  const pairCols: Column[] = (s?.series ?? []).map((b) => ({
    label: b.label,
    parts: [
      { key: 'cost', value: b.cost },
      { key: 'saving', value: b.saving },
    ],
    total: `без кэша было бы ${usd(b.cost + b.saving)}`,
    tip: [
      { key: 'cost', label: 'Потрачено', value: b.cost },
      { key: 'saving', label: 'Сэкономил кэш', value: b.saving },
    ],
  }));

  return (
    <section className="card sp-card">
      <div className="sp-head">
        <h2>Траты</h2>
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
        Все проекты: задачи доски, куратор, чаты вне доски и служебные вызовы моделей. Цены — из «Цен моделей»; настоящая стоимость BotHub — как есть.
      </p>
      {res.error && <div className="banner error">{res.error}</div>}
      {s && s.total.turns === 0 && <p className="muted">За этот срок ходов нет.</p>}
      {s && s.total.turns > 0 && (
        <>
          <div className="sp-tiles">
            <div className="sp-tile">
              <span className="muted small">Потрачено</span>
              <b className="sp-big">{usd(s.total.cost)}</b>
              <Rub
                n={s.total.cost}
                rate={rate}
              />
              <span className="muted small">
                {plural(s.total.turns, 'ход', 'хода', 'ходов')} · {formatTokens(s.total.tokens)} токенов
              </span>
            </div>
            <div className="sp-tile">
              <span className="muted small">Сэкономил кэш промптов</span>
              <b className="sp-big">{usd(s.total.saving)}</b>
              <Rub
                n={s.total.saving}
                rate={rate}
              />
              <span
                className="muted small"
                title="Экономия ÷ сколько стоили бы те же ходы без кэша"
              >
                {percent(s.total.savingShare)} от трат без кэша ({usd(s.total.noCache)})
              </span>
            </div>
          </div>
          <Unpriced m={s.total} />

          <div className="sp-h">
            <h3>Траты по {s.hourly ? 'часам' : 'дням'}</h3>
            <div className="sp-periods small">
              <button
                className={by === 'project' ? 'on' : ''}
                onClick={() => setBy('project')}
              >
                по проектам
              </button>
              <button
                className={by === 'model' ? 'on' : ''}
                onClick={() => setBy('model')}
              >
                по моделям
              </button>
            </div>
          </div>
          <BarChart
            columns={spendCols}
            series={stackSer}
            stacked
            aria={`Траты по ${s.hourly ? 'часам' : 'дням'}, ${by === 'project' ? 'по проектам' : 'по моделям'}`}
          />
          <Legend series={stackSer.map((x) => ({ key: x.key, label: nameOf(x.key) }))} />

          <div className="sp-h">
            <h3>Экономия кэша по {s.hourly ? 'часам' : 'дням'}</h3>
            <span className="muted small">
              за срок {usd(s.total.saving)} · {percent(s.total.savingShare)}
            </span>
          </div>
          <BarChart
            columns={pairCols}
            series={pairSer}
            stacked={false}
            aria="Потрачено и сэкономлено кэшем"
          />
          <Legend series={pairSer} />

          <div className="sp-two">
            <div>
              <h3 className="sp-h3">Доля проектов</h3>
              <ShareBars
                rows={s.projects.map((p) => ({ key: p.pid, label: p.name, cost: p.cost }))}
                total={s.total.cost}
                series={projectSeries}
              />
            </div>
            <div>
              <h3 className="sp-h3">Доля моделей</h3>
              <ShareBars
                rows={s.models.map((m) => ({ key: m.model, label: m.model, cost: m.cost }))}
                total={s.total.cost}
                series={modelSeries}
              />
            </div>
          </div>

          <h3 className="sp-h3">По проектам</h3>
          <div className="sp-scroll">
            <table className="sp-table small">
              <thead>
                <tr>
                  <th>Проект</th>
                  <th>Потрачено</th>
                  <th>Экономия кэша</th>
                  <th title="Экономия ÷ траты без кэша">%</th>
                  <th>Токенов</th>
                  <th>Ходов</th>
                </tr>
              </thead>
              <tbody>
                {s.projects.map((p) => (
                  <Fragment key={p.pid}>
                    <tr
                      className="sp-row"
                      onClick={() => setOpen(open === p.pid ? null : p.pid)}
                      title="Задачи, куратор, чаты, служебные"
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
                            {part.unpricedTurns > 0 && <span className="sp-warn"> · без цены: {formatTokens(part.unpricedTokens)} ток.</span>}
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

          <h3 className="sp-h3">По моделям</h3>
          <div className="sp-scroll">
            <table className="sp-table small">
              <thead>
                <tr>
                  <th>Модель</th>
                  <th>Потрачено</th>
                  <th>Экономия кэша</th>
                  <th>%</th>
                  <th>Токенов</th>
                  <th>Ходов</th>
                </tr>
              </thead>
              <tbody>
                {s.models.map((m) => (
                  <tr key={m.model}>
                    <td>
                      {m.model}
                      {m.unpricedTurns > 0 && <span className="sp-warn"> · без цены</span>}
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
          <b>Что не учитывается</b>
          <ul>
            <li>
              Чаты вне доски и служебные вызовы моделей (сводки, сжатие и снимки памяти, уроки, ревью правил) записываются{' '}
              {s.otherSince ? `с ${new Date(s.otherSince).toLocaleDateString('ru')}` : 'с этой версии панели'}; раньше их траты нигде не сохранялись.
            </li>
            <li>У служебных вызовов CLIProxy не сообщает запись в кэш — их экономия считается только по чтению из кэша.</li>
            <li>Агенты, запущенные вне панели (свой терминал, IDE, agtx), сюда не попадают. Журнал при разрастании хранит последние {s.keepDays} дней.</li>
          </ul>
        </div>
      )}
    </section>
  );
}
