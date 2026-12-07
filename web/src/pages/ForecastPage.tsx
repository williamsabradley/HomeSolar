// Forecasting (unit 13): predicted vs actual profile of a tag, kWh tiles, a 7-day daily energy
// forecast and a backtest of every method. All predictions come from the site's own history.
import { useEffect, useMemo, useRef, useState } from 'react';
import EChart from '../components/EChart';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';
import { axisStyle, escapeHtml, legendBase, tooltipBase } from '../widgets/lib/chart';
import { cssVar } from '../widgets/lib/palette';
import { fmtKwh, todayLocal } from './ReportsApi';
import { CostsPanel } from './CostsPanel';
import {
  type Accuracy,
  BUCKETS,
  type DailyForecast,
  daylightWindow,
  displayUnit,
  forecastApi,
  type ForecastMethod,
  type ForecastProfile,
  hasPrediction,
  isSolarTag,
  labelsFor,
  methodLabel,
  METHODS,
  PRESETS,
} from './ForecastApi';

const REFRESH_MS = 60_000;

type Target = 'today' | 'tomorrow' | 'date';

/** Clock time of `ms` in the server's zone `tz` (e.g. "6am", "12:30pm"). */
function fmtTime(ms: number, tz?: string): string {
  let h: number;
  let m: number;
  try {
    const parts = new Intl.DateTimeFormat('en-GB', { hour: 'numeric', minute: 'numeric', hourCycle: 'h23', timeZone: tz }).formatToParts(ms);
    h = Number(parts.find((x) => x.type === 'hour')?.value ?? 0);
    m = Number(parts.find((x) => x.type === 'minute')?.value ?? 0);
  } catch {
    const d = new Date(ms);
    h = d.getHours();
    m = d.getMinutes();
  }
  const h12 = h % 12 === 0 ? 12 : h % 12;
  return m === 0 ? `${h12}${h < 12 ? 'am' : 'pm'}` : `${h12}:${String(m).padStart(2, '0')}${h < 12 ? 'am' : 'pm'}`;
}

function fmtNum(v: number | null | undefined, unit: string, digits = 2): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '–';
  return `${v.toFixed(digits)} ${unit}`.trim();
}

// ---- profile chart ----

function profileOption(p: ForecastProfile, labels: { actual: string; predicted: string }, now: number) {
  const { unit, div } = displayUnit(p.unit);
  const step = p.bucket_min * 60_000;
  const scale = (v: number | null) => (v === null ? null : v / div);
  const green = cssVar('--battery');
  const gold = cssVar('--solar');
  const win = isSolarTag(p.tag) ? daylightWindow(p.points, p.bucket_min) : null;
  const dayStart = p.points[0]?.t ?? 0;
  const dayEnd = (p.points[p.points.length - 1]?.t ?? 0) + step;
  // Values are plotted at bucket centres.
  const xs = p.points.map((x) => x.t + step / 2);
  const pair = (f: (x: (typeof p.points)[number]) => number | null) => p.points.map((x, i) => [xs[i], f(x)]);
  const showNow = now >= dayStart && now < dayEnd;
  return {
    grid: { left: 56, right: 20, top: 40, bottom: 32 },
    legend: { ...legendBase(), right: 0, data: [labels.actual, labels.predicted] },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      formatter: (raw: unknown) => {
        const items = (Array.isArray(raw) ? raw : [raw]) as { dataIndex: number }[];
        if (!items.length) return '';
        const pt = p.points[items[0].dataIndex];
        if (!pt) return '';
        const d = (v: number | null) => fmtNum(scale(v), unit);
        let h = `<b>${fmtTime(pt.t, p.tz)}–${fmtTime(pt.t + step, p.tz)}</b>`;
        h += `<br/><span style="color:${gold}">●</span> ${escapeHtml(labels.predicted)}: <b>${d(pt.predicted)}</b>`;
        if (pt.low !== null && pt.high !== null) h += `<br/><span style="opacity:.7">range ${d(pt.low)} – ${d(pt.high)}</span>`;
        if (pt.actual !== null) h += `<br/><span style="color:${green}">●</span> ${escapeHtml(labels.actual)}: <b>${d(pt.actual)}</b>`;
        return h;
      },
    },
    xAxis: {
      type: 'time',
      min: win ? win[0] : dayStart,
      max: win ? win[1] : dayEnd,
      ...axisStyle(),
      axisLabel: { ...axisStyle().axisLabel, formatter: (v: number) => fmtTime(v, p.tz) },
      splitLine: { show: false },
    },
    yAxis: { type: 'value', name: unit, min: p.unit === 'W' || p.unit === 'kW' ? 0 : undefined, ...axisStyle() },
    series: [
      // Low–high band: an invisible base plus a stacked filled difference.
      {
        id: '__low',
        type: 'line',
        stack: 'band',
        symbol: 'none',
        silent: true,
        lineStyle: { opacity: 0 },
        data: pair((x) => scale(x.low)),
        tooltip: { show: false },
      },
      {
        id: '__band',
        type: 'line',
        stack: 'band',
        symbol: 'none',
        silent: true,
        lineStyle: { opacity: 0 },
        areaStyle: { color: gold, opacity: 0.12 },
        data: pair((x) => (x.low === null || x.high === null ? null : (x.high - x.low) / div)),
        tooltip: { show: false },
      },
      {
        id: 'predicted',
        name: labels.predicted,
        type: 'line',
        symbol: 'none',
        smooth: 0.3,
        lineStyle: { color: gold, width: 2, type: 'dashed' },
        itemStyle: { color: gold },
        data: pair((x) => scale(x.predicted)),
        z: 3,
      },
      {
        id: 'actual',
        name: labels.actual,
        type: 'line',
        symbol: 'none',
        smooth: 0.3,
        connectNulls: false,
        lineStyle: { color: green, width: 2.5 },
        itemStyle: { color: green },
        areaStyle: { color: green, opacity: 0.15 },
        data: pair((x) => scale(x.actual)),
        z: 4,
        markLine: showNow
          ? {
              silent: true,
              symbol: 'none',
              label: { formatter: 'now', color: cssVar('--muted') },
              lineStyle: { color: cssVar('--muted'), type: 'dotted' },
              data: [{ xAxis: now }],
            }
          : undefined,
      },
    ],
  };
}

// ---- daily bars ----

function dailyOption(gen?: DailyForecast, cons?: DailyForecast) {
  const base = gen ?? cons;
  if (!base) return {};
  const labels = base.days.map((d) => {
    const dt = new Date(`${d.date}T00:00:00Z`);
    return dt.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', timeZone: 'UTC' });
  });
  const bar = (f: DailyForecast | undefined, name: string, color: string) => ({
    type: 'bar',
    name,
    barMaxWidth: 28,
    itemStyle: { color, borderRadius: [4, 4, 0, 0] },
    data: base.days.map((_, i) => f?.days[i]?.predicted ?? null),
  });
  const range = (f: DailyForecast | undefined, i: number) => {
    const d = f?.days[i];
    return d && d.low !== null && d.high !== null ? ` <span style="opacity:.7">(${fmtKwh(d.low)} – ${fmtKwh(d.high)})</span>` : '';
  };
  return {
    grid: { left: 56, right: 16, top: 36, bottom: 28 },
    legend: { ...legendBase(), right: 0 },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      axisPointer: { type: 'shadow' },
      formatter: (items: { marker: string; seriesName: string; value: number | null; dataIndex: number; seriesIndex: number }[]) => {
        if (!items.length) return '';
        const i = items[0].dataIndex;
        let h = `<b>${escapeHtml(labels[i])}</b>`;
        for (const it of items) {
          const f = it.seriesIndex === 0 ? gen : cons;
          h += `<br/>${it.marker}${escapeHtml(it.seriesName)}: <b>${fmtKwh(it.value)}</b>${range(f, i)}`;
        }
        return h;
      },
    },
    xAxis: { type: 'category', data: labels, ...axisStyle() },
    yAxis: { type: 'value', name: 'kWh', min: 0, ...axisStyle() },
    series: [bar(gen, 'Generation', cssVar('--solar')), bar(cons, 'Consumption', cssVar('--load'))],
  };
}

// ---- pieces ----

function KwhTile({ title, value, sub, color }: { title: string; value: number | null | undefined; sub?: string; color?: string }) {
  return (
    <div className="card">
      <div className="muted" style={{ fontSize: '0.85rem' }}>
        {title}
      </div>
      <div style={{ fontSize: '1.6rem', fontWeight: 700, color, fontVariantNumeric: 'tabular-nums' }}>{fmtKwh(value)}</div>
      {sub && (
        <div className="muted" style={{ fontSize: '0.8rem' }}>
          {sub}
        </div>
      )}
    </div>
  );
}

function EmptyState({ p }: { p?: ForecastProfile }) {
  return (
    <div style={{ padding: '2rem 1rem', textAlign: 'center' }}>
      <div style={{ fontWeight: 600, marginBottom: '0.5rem' }}>Not enough history yet</div>
      <div className="muted" style={{ maxWidth: 640, margin: '0 auto' }}>
        {p ? `${methodLabel(p.method)} found no usable day of ${p.name || p.tag} before ${p.date}. ` : ''}
        Forecasts are built only from data this site has recorded (a day counts once at least half of it has data). Each method needs:
        <ul style={{ textAlign: 'left', display: 'inline-block', marginTop: '0.5rem' }}>
          {METHODS.map((m) => (
            <li key={m.id}>
              <b>{m.label}</b>: {m.needs}
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

function AccuracyTable({ acc }: { acc?: Accuracy }) {
  if (!acc) return <div className="muted">Loading…</div>;
  const evaluated = acc.methods.some((m) => m.days_evaluated > 0);
  if (!evaluated) {
    return <div className="muted">No complete day with earlier history to backtest yet (needs at least 2 days of data).</div>;
  }
  const { unit, div } = displayUnit(acc.unit);
  const v = (x: number | null) => (x === null ? '–' : `${(x / div).toFixed(div === 1 ? 1 : 3)} ${unit}`);
  return (
    <table>
      <thead>
        <tr>
          <th>Method</th>
          <th>Days tested</th>
          <th title="Mean absolute error per bucket">MAE</th>
          <th title="Mean of predicted − actual (positive = over-predicts)">Bias</th>
          <th title={`Mean absolute percentage error of the daily total (${acc.total_unit})`}>Daily total error</th>
        </tr>
      </thead>
      <tbody>
        {acc.methods.map((m) => (
          <tr key={m.method} style={m.best ? { background: 'color-mix(in srgb, var(--battery) 14%, transparent)' } : undefined}>
            <td>
              {methodLabel(m.method)}
              {m.best && (
                <span style={{ marginLeft: '0.5rem', color: 'var(--battery)', fontWeight: 600, fontSize: '0.8rem' }}>best</span>
              )}
            </td>
            <td>{m.days_evaluated}</td>
            <td>{v(m.mae)}</td>
            <td>{v(m.bias)}</td>
            <td>{m.mape_pct === null ? '–' : `${m.mape_pct.toFixed(1)}%`}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

// ---- page ----

/**
 * Like useAsync, but replies of superseded runs are dropped. Data is kept only while the part of
 * `key` before '#' is unchanged (the part after '#' only forces a reload).
 */
function useFresh<T>(loader: () => Promise<T>, key: string): T | undefined {
  const [state, setState] = useState<{ key: string; data: T }>();
  const seq = useRef(0);
  const loaderRef = useRef(loader);
  loaderRef.current = loader;
  useEffect(() => {
    const n = ++seq.current;
    loaderRef
      .current()
      .then((data) => {
        if (n === seq.current) setState({ key, data });
      })
      .catch(() => {
        if (n === seq.current) setState(undefined);
      });
  }, [key]);
  return state && state.key.split('#')[0] === key.split('#')[0] ? state.data : undefined;
}

export default function ForecastPage() {
  const [tag, setTag] = useState('pv_power');
  const [method, setMethod] = useState<ForecastMethod>('week');
  const [target, setTarget] = useState<Target>('today');
  const [customDate, setCustomDate] = useState(() => todayLocal());
  const [bucket, setBucket] = useState(15);
  const [tick, setTick] = useState(0);

  // 'today'/'tomorrow' are resolved by the server in its own time zone.
  const date = target === 'date' ? customDate : target;
  // Changes at the browser's midnight (re-rendered every minute), to refresh day-based data.
  const day = todayLocal();

  const { data: tags } = useAsync(() => api.tags(), []);
  const tagRow = tags?.find((t) => t.key === tag);
  const labels = labelsFor(tag, tagRow?.name);

  // Auto-refresh the actual values (and everything derived from today) every minute.
  useEffect(() => {
    const t = setInterval(() => setTick((x) => x + 1), REFRESH_MS);
    return () => clearInterval(t);
  }, []);

  // Main profile: aborted when inputs change; cleared when they change or a request fails.
  const key = `${tag}|${method}|${date}|${bucket}`;
  const [stored, setStored] = useState<{ key: string; p: ForecastProfile }>();
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    const ac = new AbortController();
    setLoading(true);
    forecastApi
      .profile({ tag, method, date, bucket }, ac.signal)
      .then((p) => {
        setStored({ key, p });
        setError(undefined);
      })
      .catch((e: unknown) => {
        if (ac.signal.aborted) return;
        setStored(undefined);
        setError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!ac.signal.aborted) setLoading(false);
      });
    return () => ac.abort();
  }, [key, tag, method, date, bucket, tick]);
  const current = stored?.key === key ? stored.p : undefined;

  // kWh tiles always describe today and tomorrow.
  const todayP = useFresh(() => forecastApi.profile({ tag, method, date: 'today', bucket: 15 }), `${tag}|${method}#${tick}`);
  const tomorrowP = useFresh(() => forecastApi.profile({ tag, method, date: 'tomorrow', bucket: 60 }), `${tag}|${method}#${day}`);
  const genDaily = useFresh(() => forecastApi.daily('generation', method, 7), `${method}#${day}`);
  const consDaily = useFresh(() => forecastApi.daily('consumption', method, 7), `${method}#${day}`);
  const acc = useFresh(() => forecastApi.accuracy(tag, 14, 15), `${tag}#${day}`);

  const option = useMemo(
    () => (current && hasPrediction(current) ? profileOption(current, labels, Date.now()) : null),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [current, labels.actual, labels.predicted],
  );
  const dailyOpt = useMemo(() => dailyOption(genDaily, consDaily), [genDaily, consDaily]);
  const energyTag = todayP?.predicted_kwh !== null && todayP?.predicted_kwh !== undefined;
  const dailyHasData = [genDaily, consDaily].some((f) => f?.days.some((d) => d.predicted !== null));

  const presetTags = new Set(PRESETS.map((p) => p.tag));
  const otherTags = (tags ?? []).filter((t) => !presetTags.has(t.key) && t.kind !== 'state');

  return (
    <div className="page">
      <h1>Forecast</h1>
      <div className="toolbar">
        <label>
          Tag
          <select value={tag} onChange={(e) => setTag(e.target.value)}>
            <optgroup label="Presets">
              {PRESETS.map((p) => (
                <option key={p.id} value={p.tag}>
                  {p.label}
                </option>
              ))}
            </optgroup>
            {otherTags.length > 0 && (
              <optgroup label="Other tags">
                {otherTags.map((t) => (
                  <option key={t.id} value={t.key}>
                    {t.name} ({t.key})
                  </option>
                ))}
              </optgroup>
            )}
          </select>
        </label>
        <label>
          Method
          <select value={method} onChange={(e) => setMethod(e.target.value as ForecastMethod)}>
            {METHODS.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>
        </label>
        <label>
          Target
          <select value={target} onChange={(e) => setTarget(e.target.value as Target)}>
            <option value="today">Today</option>
            <option value="tomorrow">Tomorrow</option>
            <option value="date">Date…</option>
          </select>
        </label>
        {target === 'date' && (
          <label>
            Date
            <input type="date" value={customDate} onChange={(e) => e.target.value && setCustomDate(e.target.value)} />
          </label>
        )}
        <label>
          Bucket
          <select value={bucket} onChange={(e) => setBucket(Number(e.target.value))}>
            {BUCKETS.map((b) => (
              <option key={b} value={b}>
                {b} min
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="card" style={{ marginBottom: '1rem' }}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline', flexWrap: 'wrap', gap: '0.5rem' }}>
          <h2 style={{ margin: 0 }}>{labels.title}</h2>
          <span className="muted" style={{ fontSize: '0.85rem' }}>
            {current
              ? `${target === 'today' ? 'Today' : target === 'tomorrow' ? 'Tomorrow' : current.date} · ${methodLabel(method)} · ${current.days_used} day${current.days_used === 1 ? '' : 's'} of history${current.predicted_kwh !== null ? ` · ${fmtKwh(current.predicted_kwh)} predicted` : ''}`
              : loading
                ? 'Loading…'
                : ''}
          </span>
        </div>
        {error && <div className="error">{error}</div>}
        {option ? (
          <EChart option={option} style={{ height: 360 }} />
        ) : current && !hasPrediction(current) ? (
          <EmptyState p={current} />
        ) : (
          <div style={{ height: 360 }} className="center muted">
            {loading ? 'Loading…' : ''}
          </div>
        )}
      </div>

      {energyTag && (
        <div className="grid-cards" style={{ marginBottom: '1rem' }}>
          <KwhTile title="Predicted today" value={todayP?.predicted_kwh} color="var(--solar)" sub={methodLabel(method)} />
          <KwhTile title="Actual so far" value={todayP?.actual_kwh_so_far} color="var(--battery)" />
          <KwhTile title="Remaining (predicted)" value={todayP?.remaining_predicted_kwh} />
          <KwhTile title="Tomorrow (predicted)" value={tomorrowP?.predicted_kwh} color="var(--solar)" />
        </div>
      )}

      <div className="card" style={{ marginBottom: '1rem' }}>
        <h2>Next 7 days (kWh)</h2>
        {dailyHasData ? (
          <EChart option={dailyOpt} style={{ height: 280 }} />
        ) : (
          <div className="muted">
            No daily energy history yet: the daily forecast uses the energy counters (as in Energy reports) and needs{' '}
            {METHODS.find((m) => m.id === method)?.needs}.
          </div>
        )}
      </div>

      <div className="card">
        <h2>Accuracy (last 14 days, {labels.title.replace(/ forecast$/, '').toLowerCase()})</h2>
        <p className="muted" style={{ marginTop: 0, fontSize: '0.85rem' }}>
          Each complete day is predicted from the days before it only, then compared with what happened.
        </p>
        <AccuracyTable acc={acc} />
      </div>

      <div className="card" style={{ marginTop: '1rem' }}>
        <h2>Costs &amp; savings forecast</h2>
        <CostsPanel mode="forecast" />
      </div>
    </div>
  );
}
