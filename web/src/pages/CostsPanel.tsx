// Electricity costs & savings (unit 15). Self-contained so it can be mounted on the Forecast page
// (`<CostsPanel mode="forecast" />`) as well as on /costs.
import { type CSSProperties, useMemo, useState } from 'react';
import EChart from '../components/EChart';
import { useAsync } from '../api/hooks';
import { axisStyle, escapeHtml, legendBase, tooltipBase } from '../widgets/lib/chart';
import { cssVar } from '../widgets/lib/palette';
import {
  centsPerKwh,
  costsApi,
  cumulative,
  type CostsResponse,
  type ForecastResponse,
  type Insight,
  type Method,
  money,
  type Period,
} from './CostsApi';

export interface CostsPanelProps {
  mode: 'forecast' | 'history';
}

export function Tile({ label, value, sub, color }: { label: string; value: string; sub?: string; color?: string }) {
  return (
    <div className="card" style={{ padding: '0.8rem 1rem' }}>
      <div className="muted" style={{ fontSize: '0.85rem', display: 'flex', alignItems: 'center', gap: 6 }}>
        {color && <span style={{ width: 10, height: 10, borderRadius: 3, background: color, display: 'inline-block' }} />}
        {label}
      </div>
      <div style={{ fontSize: '1.5rem', fontWeight: 600, margin: '0.2rem 0' }}>{value}</div>
      {sub && <div className="muted" style={{ fontSize: '0.8rem' }}>{sub}</div>}
    </div>
  );
}

const tiles: CSSProperties = {
  display: 'grid',
  gridTemplateColumns: 'repeat(auto-fill, minmax(180px, 1fr))',
  gap: '0.75rem',
  marginBottom: '1rem',
};

export function InsightTip({ insight }: { insight: Insight }) {
  const lo = insight.export_rate_min_per_kwh;
  const hi = insight.export_rate_max_per_kwh;
  const exportRange = lo === null || hi === null ? 'nothing' : lo === hi ? centsPerKwh(lo) : `${centsPerKwh(lo)}–${centsPerKwh(hi)}`;
  return (
    <div className="card" style={{ marginBottom: '1rem', borderLeft: '3px solid var(--solar)' }}>
      <strong>Tip:</strong> using a kWh of your solar at home saves {centsPerKwh(insight.self_consumption_value_per_kwh)}; exporting it earns{' '}
      {exportRange}
      {insight.export_value_per_kwh !== null && <> (you averaged {centsPerKwh(insight.export_value_per_kwh)} per exported kWh)</>}.
      {insight.peak_export_share_pct !== null && (
        <span className="muted"> {insight.peak_export_share_pct}% of your exports fell in the top-rate export window.</span>
      )}{' '}
      <span className="muted">Shift flexible loads (pool pump, dishwasher, hot water) into sunny hours.</span>
    </div>
  );
}

const METHODS: { id: Method; label: string }[] = [
  { id: 'blend', label: 'Blend (50% week, 30% yesterday, 20% month)' },
  { id: 'yesterday', label: 'Like yesterday' },
  { id: 'week', label: 'Last 7 days' },
  { id: 'month', label: 'Last 30 days' },
];

function ForecastView() {
  const [method, setMethod] = useState<Method>('blend');
  const { data, error, loading } = useAsync(() => costsApi.forecast(method, 7), [method], 5 * 60_000);
  return (
    <div>
      <div className="toolbar">
        <label style={{ flexDirection: 'row', alignItems: 'center' }}>
          Method
          <select value={method} onChange={(e) => setMethod(e.target.value as Method)}>
            {METHODS.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>
        </label>
        {data && (
          <span className="muted">
            {data.plan_name} · {data.days_used} day{data.days_used === 1 ? '' : 's'} of history used
          </span>
        )}
        {loading && <span className="muted">Loading…</span>}
      </div>
      {error && <p className="error">{error}</p>}
      {data && <ForecastBody f={data} />}
    </div>
  );
}

function ForecastBody({ f }: { f: ForecastResponse }) {
  const p = f.today.projected;
  const option = useMemo(() => forecastOption(f), [f]);
  return (
    <>
      <div style={tiles}>
        <Tile
          label="Today's projected bill"
          value={money(p?.net_cost ?? null)}
          sub={`so far ${money(f.today.actual.net_cost)}${f.today.band ? ` · range ${money(f.today.band.net_cost_low)}–${money(f.today.band.net_cost_high)}` : ''}`}
          color="var(--grid)"
        />
        <Tile
          label="Saved today"
          value={money(p?.savings ?? f.today.actual.savings)}
          sub={p ? `so far ${money(f.today.actual.savings)}` : 'so far'}
          color="var(--battery)"
        />
        <Tile
          label="Projected this month"
          value={money(f.projected_month?.net_cost ?? null)}
          sub={f.projected_month ? `${f.projected_month.days_actual} measured + ${f.projected_month.days_predicted} predicted days` : undefined}
        />
        <Tile label="Projected quarterly bill" value={money(f.projected_quarter_bill)} sub="next 91 days" />
        <Tile label="Projected annual savings" value={money(f.projected_annual_savings, 0)} sub="next 365 days, no seasonal adjustment" color="var(--battery)" />
      </div>
      {f.message && <p className="muted">{f.message}</p>}
      {f.days.length > 0 && (
        <div className="card" style={{ marginBottom: '1rem' }}>
          <h2>Next {f.days.length} days: predicted net cost and savings</h2>
          <EChart option={option} style={{ height: 300 }} />
          <p className="muted" style={{ fontSize: '0.8rem', margin: '0.4rem 0 0' }}>
            {f.days.every((d) => d.net_cost >= 0) && 'Bar height = what the day would cost without solar. '}The band shows the {f.days_used >= 5 ? '10th–90th percentile' : 'min–max'} of net cost
            across the history days used.
          </p>
        </div>
      )}
      <InsightTip insight={f.insight} />
      <p className="muted" style={{ fontSize: '0.8rem' }}>
        {f.note}
      </p>
    </>
  );
}

function forecastOption(f: ForecastResponse) {
  const cats = f.days.map((d) => new Date(`${d.date}T00:00:00`).toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' }));
  const low = f.days.map((d) => d.band?.net_cost_low ?? d.net_cost);
  const high = f.days.map((d) => d.band?.net_cost_high ?? d.net_cost);
  return {
    grid: { left: 50, right: 16, top: 36, bottom: 30 },
    legend: { ...legendBase(), data: ['Net cost', 'Savings', 'Net cost range'] },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      axisPointer: { type: 'shadow' },
      formatter: (items: { dataIndex: number }[]) => {
        const d = f.days[items[0]?.dataIndex ?? 0];
        if (!d) return '';
        const band = d.band ? `<br/>Range ${money(d.band.net_cost_low)} – ${money(d.band.net_cost_high)}` : '';
        return `<b>${escapeHtml(cats[items[0].dataIndex])}</b><br/>Net cost ${money(d.net_cost)}${band}<br/>Savings ${money(d.savings)}<br/>Without solar ${money(d.without_solar_cost)}`;
      },
    },
    xAxis: { type: 'category', data: cats, ...axisStyle() },
    yAxis: { type: 'value', ...axisStyle(), axisLabel: { ...axisStyle().axisLabel, formatter: (v: number) => `$${v}` } },
    series: [
      { name: 'Net cost', type: 'bar', stack: 'c', data: f.days.map((d) => d.net_cost), itemStyle: { color: cssVar('--grid') }, barMaxWidth: 36 },
      {
        name: 'Savings',
        type: 'bar',
        stack: 'c',
        data: f.days.map((d) => d.savings),
        itemStyle: { color: cssVar('--battery'), borderRadius: [4, 4, 0, 0] },
        barMaxWidth: 36,
      },
      { name: '__low', type: 'line', stack: 'band', data: low, lineStyle: { opacity: 0 }, symbol: 'none', silent: true, tooltip: { show: false } },
      {
        name: 'Net cost range',
        type: 'line',
        stack: 'band',
        data: high.map((h, i) => Math.max(0, h - low[i])),
        lineStyle: { opacity: 0 },
        symbol: 'none',
        areaStyle: { color: cssVar('--text'), opacity: 0.18 },
        itemStyle: { color: cssVar('--text') },
        silent: true,
      },
    ],
  };
}

const RANGES: Record<Period, { label: string; from?: string }[]> = {
  day: [
    { label: 'Last 31 days' },
    { label: 'Last 7 days', from: 'now-6d' },
    { label: 'Last 90 days', from: 'now-89d' },
  ],
  week: [{ label: 'Last 12 weeks' }, { label: 'Last 26 weeks', from: 'now-25w' }, { label: 'Last 52 weeks', from: 'now-51w' }],
  month: [{ label: 'Last 12 months' }, { label: 'Last 24 months', from: 'now-730d' }],
  year: [{ label: 'All years' }],
};

function HistoryView() {
  const [period, setPeriod] = useState<Period>('day');
  const [rangeIx, setRangeIx] = useState(0);
  const range = RANGES[period][rangeIx] ?? RANGES[period][0];
  const { data, error, loading } = useAsync(() => costsApi.costs(period, range.from), [period, range.from], 5 * 60_000);
  return (
    <div>
      <div className="toolbar">
        <label style={{ flexDirection: 'row', alignItems: 'center' }}>
          Period
          <select
            value={period}
            onChange={(e) => {
              setPeriod(e.target.value as Period);
              setRangeIx(0);
            }}
          >
            <option value="day">Day</option>
            <option value="week">Week</option>
            <option value="month">Month</option>
            <option value="year">Year</option>
          </select>
        </label>
        {RANGES[period].map((r, i) => (
          <button key={r.label} className={i === rangeIx ? 'primary' : undefined} onClick={() => setRangeIx(i)}>
            {r.label}
          </button>
        ))}
        <a href={costsApi.csvUrl(period, range.from)} download>
          <button>CSV</button>
        </a>
        {loading && <span className="muted">Loading…</span>}
      </div>
      {error && <p className="error">{error}</p>}
      {data && <HistoryBody r={data} />}
    </div>
  );
}

function HistoryBody({ r }: { r: CostsResponse }) {
  const t = r.totals;
  const bars = useMemo(() => historyOption(r), [r]);
  const donut = useMemo(
    () => ({
      tooltip: { ...tooltipBase(), trigger: 'item', valueFormatter: (v: number) => money(v) },
      legend: { ...legendBase(), right: 0 },
      series: [
        {
          type: 'pie',
          radius: ['50%', '75%'],
          top: 24,
          itemStyle: { borderColor: cssVar('--panel'), borderWidth: 2, borderRadius: 4 },
          label: { color: cssVar('--text'), formatter: (p: { name: string; value: number }) => `${p.name}\n${money(p.value)}` },
          data: [
            { name: 'Avoided imports', value: t.avoided_import, itemStyle: { color: cssVar('--load') } },
            { name: 'Export credit', value: t.export_credit, itemStyle: { color: cssVar('--solar') } },
          ],
        },
      ],
    }),
    [t],
  );
  const cum = useMemo(() => {
    const vals = cumulative(r.rows.map((x) => x.savings));
    return {
      grid: { left: 56, right: 16, top: 20, bottom: 30 },
      tooltip: { ...tooltipBase(), trigger: 'axis', valueFormatter: (v: number) => money(v) },
      xAxis: { type: 'category', data: r.rows.map((x) => x.label), ...axisStyle() },
      yAxis: { type: 'value', ...axisStyle(), axisLabel: { ...axisStyle().axisLabel, formatter: (v: number) => `$${v}` } },
      series: [
        {
          name: 'Cumulative savings',
          type: 'line',
          data: vals,
          symbol: 'circle',
          symbolSize: 6,
          lineStyle: { width: 2, color: cssVar('--battery') },
          itemStyle: { color: cssVar('--battery') },
          areaStyle: { color: cssVar('--battery'), opacity: 0.1 },
        },
      ],
    };
  }, [r]);
  const hasData = r.rows.some((x) => x.days > 0);
  return (
    <>
      <div style={tiles}>
        <Tile label="Total saved" value={money(t.savings)} sub={`vs ${money(t.without_solar_cost)} without solar`} color="var(--battery)" />
        <Tile label="Net cost" value={money(t.net_cost)} sub={`${t.days} day${t.days === 1 ? '' : 's'} with data`} color="var(--grid)" />
        <Tile label="Export credit" value={money(t.export_credit)} sub={`${t.export_kwh.toFixed(1)} kWh exported`} color="var(--solar)" />
        <Tile label="Avoided imports" value={money(t.avoided_import)} sub={`${t.solar_to_home_kwh.toFixed(1)} kWh of solar used at home`} color="var(--load)" />
      </div>
      {!hasData && <p className="muted">No measured data in this range yet.</p>}
      {hasData && (
        <>
          <div className="card" style={{ marginBottom: '1rem' }}>
            <h2>Costs per {r.period}</h2>
            <EChart option={bars} style={{ height: 320 }} />
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(320px, 1fr))', gap: '1rem', marginBottom: '1rem' }}>
            <div className="card">
              <h2>Where the savings come from</h2>
              <EChart option={donut} style={{ height: 260 }} />
            </div>
            <div className="card">
              <h2>Cumulative savings</h2>
              <EChart option={cum} style={{ height: 260 }} />
            </div>
          </div>
          <InsightTip insight={r.insight} />
        </>
      )}
      <div className="card" style={{ overflowX: 'auto', marginBottom: '1rem' }}>
        <table>
          <thead>
            <tr>
              <th>{r.period[0].toUpperCase() + r.period.slice(1)}</th>
              <th>Import kWh</th>
              <th>Export kWh</th>
              <th>Load kWh</th>
              <th>Import</th>
              <th>Supply</th>
              <th>Export credit</th>
              <th>Net cost</th>
              <th>Without solar</th>
              <th>Saved</th>
            </tr>
          </thead>
          <tbody>
            {[...r.rows].reverse().map((x) => (
              <tr key={x.start} className={x.days === 0 ? 'muted' : undefined}>
                <td>{x.label}</td>
                <td>{x.import_kwh.toFixed(1)}</td>
                <td>{x.export_kwh.toFixed(1)}</td>
                <td>{x.load_kwh.toFixed(1)}</td>
                <td>{money(x.import_cost)}</td>
                <td>{money(x.supply_cost)}</td>
                <td>{money(x.export_credit)}</td>
                <td>{money(x.net_cost)}</td>
                <td>{money(x.without_solar_cost)}</td>
                <td>{money(x.savings)}</td>
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr>
              <th>Total</th>
              <th>{t.import_kwh.toFixed(1)}</th>
              <th>{t.export_kwh.toFixed(1)}</th>
              <th>{t.load_kwh.toFixed(1)}</th>
              <th>{money(t.import_cost)}</th>
              <th>{money(t.supply_cost)}</th>
              <th>{money(t.export_credit)}</th>
              <th>{money(t.net_cost)}</th>
              <th>{money(t.without_solar_cost)}</th>
              <th>{money(t.savings)}</th>
            </tr>
          </tfoot>
        </table>
      </div>
      <p className="muted" style={{ fontSize: '0.8rem' }}>
        {r.plan_name}. {r.note} Supply is charged for each day with data.
      </p>
    </>
  );
}

function historyOption(r: CostsResponse) {
  const cats = r.rows.map((x) => x.label);
  return {
    grid: { left: 56, right: 16, top: 36, bottom: 30 },
    legend: { ...legendBase(), data: ['Import cost', 'Supply', 'Export credit', 'Savings'] },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      axisPointer: { type: 'shadow' },
      formatter: (items: { dataIndex: number }[]) => {
        const x = r.rows[items[0]?.dataIndex ?? 0];
        if (!x) return '';
        return [
          `<b>${escapeHtml(x.label)}</b>`,
          `Import cost ${money(x.import_cost)}`,
          `Supply ${money(x.supply_cost)}`,
          `Export credit −${money(x.export_credit)}`,
          `<b>Net cost ${money(x.net_cost)}</b>`,
          `Savings ${money(x.savings)}`,
        ].join('<br/>');
      },
    },
    xAxis: { type: 'category', data: cats, ...axisStyle() },
    yAxis: { type: 'value', ...axisStyle(), axisLabel: { ...axisStyle().axisLabel, formatter: (v: number) => `$${v}` } },
    series: [
      { name: 'Import cost', type: 'bar', stack: 'cost', data: r.rows.map((x) => x.import_cost), itemStyle: { color: cssVar('--grid') }, barMaxWidth: 36 },
      {
        name: 'Supply',
        type: 'bar',
        stack: 'cost',
        data: r.rows.map((x) => x.supply_cost),
        itemStyle: { color: cssVar('--muted'), borderRadius: [4, 4, 0, 0] },
        barMaxWidth: 36,
      },
      {
        name: 'Export credit',
        type: 'bar',
        stack: 'cost',
        data: r.rows.map((x) => -x.export_credit),
        itemStyle: { color: cssVar('--solar'), borderRadius: [0, 0, 4, 4] },
        barMaxWidth: 36,
      },
      {
        name: 'Savings',
        type: 'line',
        data: r.rows.map((x) => x.savings),
        symbol: 'circle',
        symbolSize: 8,
        lineStyle: { width: 2, color: cssVar('--battery') },
        itemStyle: { color: cssVar('--battery') },
      },
    ],
  };
}

/** Costs & savings panel: `forecast` = projected bills; `history` = measured costs per period. */
export function CostsPanel({ mode }: CostsPanelProps) {
  return mode === 'forecast' ? <ForecastView /> : <HistoryView />;
}

export default CostsPanel;
