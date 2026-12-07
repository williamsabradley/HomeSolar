// Energy reports (unit 5): per-day/week/month/year kWh from the inverter's energy counters.
import { useCallback, useMemo, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import EChart from '../components/EChart';
import '../widgets/widgets.css';
import { useAsync } from '../api/hooks';
import { axisStyle, escapeHtml, legendBase, tooltipBase } from '../widgets/lib/chart';
import { cssVar } from '../widgets/lib/palette';
import {
  addDays,
  defaultRange,
  type EnergyField,
  type EnergyReport,
  type EnergyRow,
  type EnergySummary,
  fmtKwh,
  fmtPct,
  type Period,
  periodLabel,
  presets,
  previousRange,
  type RangeQuery,
  reportsApi,
  todayLocal,
} from './ReportsApi';

const PERIODS: { id: Period; label: string }[] = [
  { id: 'day', label: 'Daily' },
  { id: 'week', label: 'Weekly' },
  { id: 'month', label: 'Monthly' },
  { id: 'year', label: 'Yearly' },
];

/** The bar-chart series: field, label and color (CSS variable or fixed hue). */
const BARS: { field: EnergyField; label: string; color: () => string }[] = [
  { field: 'generation', label: 'Generation', color: () => cssVar('--solar') },
  { field: 'consumption', label: 'Consumption', color: () => cssVar('--load') },
  { field: 'import', label: 'Import', color: () => cssVar('--grid') },
  { field: 'export', label: 'Export', color: () => '#39c5cf' },
];

// ---- summary tiles ----

function Tile({ title, row }: { title: string; row?: EnergyRow }) {
  const line = (label: string, value: string, color?: string) => (
    <div className="energy-tile-line">
      <span className="muted">
        {color && <span className="hs-swatch" style={{ background: color }} />}
        {label}
      </span>
      <span style={{ fontVariantNumeric: 'tabular-nums' }}>{value}</span>
    </div>
  );
  return (
    <div className="card energy-tile">
      <div style={{ fontWeight: 600, marginBottom: '0.2rem' }}>{title}</div>
      <div className="energy-tile-value">{fmtKwh(row?.generation)}</div>
      <div className="muted" style={{ fontSize: '0.8rem', marginTop: '-0.3rem' }}>
        generated
      </div>
      {line('Consumption', fmtKwh(row?.consumption), cssVar('--load'))}
      {line('Import', fmtKwh(row?.import), cssVar('--grid'))}
      {line('Export', fmtKwh(row?.export), '#39c5cf')}
      {line('Self-sufficiency', fmtPct(row?.self_sufficiency_pct))}
    </div>
  );
}

function SummaryTiles({ summary }: { summary?: EnergySummary }) {
  return (
    <div className="grid-cards energy-tiles" style={{ marginBottom: '1rem' }}>
      <Tile title="Today" row={summary?.today} />
      <Tile title="This week" row={summary?.week} />
      <Tile title="This month" row={summary?.month} />
      <Tile title="This year" row={summary?.year} />
    </div>
  );
}

// ---- charts ----

function barOption(rep: EnergyReport, prev: EnergyReport | undefined, stacked: boolean) {
  const labels = rep.rows.map((r) => periodLabel(rep.period, r.date));
  const series: object[] = BARS.map((b) => {
    // Stacked: sources (generation + import) vs uses (consumption + export).
    const stack = stacked ? (b.field === 'generation' || b.field === 'import' ? 'in' : 'out') : undefined;
    return {
      type: 'bar',
      name: b.label,
      stack,
      barMaxWidth: 28,
      itemStyle: { color: b.color(), borderRadius: stacked ? 0 : [4, 4, 0, 0] },
      data: rep.rows.map((r) => r[b.field]),
    };
  });
  if (prev) {
    for (const b of BARS.slice(0, 2)) {
      series.push({
        type: 'line',
        name: `${b.label} (previous)`,
        symbol: 'circle',
        symbolSize: 8,
        lineStyle: { type: 'dashed', width: 2, color: b.color() },
        itemStyle: { color: b.color() },
        data: rep.rows.map((_, i) => prev.rows[i]?.[b.field] ?? null),
      });
    }
  }
  return {
    grid: { left: 56, right: 16, top: 36, bottom: 28 },
    legend: { ...legendBase(), right: 0 },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      axisPointer: { type: 'shadow' },
      formatter: (items: { seriesName: string; marker: string; value: number | null; dataIndex: number }[]) => {
        if (!items.length) return '';
        const i = items[0].dataIndex;
        const prevDate = prev?.rows[i]?.date;
        let h = `<b>${escapeHtml(labels[i])}</b>`;
        if (prevDate) h += ` <span style="opacity:.7">vs ${escapeHtml(periodLabel(rep.period, prevDate))}</span>`;
        for (const it of items) h += `<br/>${it.marker}${escapeHtml(it.seriesName)}: <b>${fmtKwh(it.value)}</b>`;
        return h;
      },
    },
    xAxis: { type: 'category', data: labels, ...axisStyle() },
    yAxis: { type: 'value', name: 'kWh', ...axisStyle() },
    series,
  };
}

function pctOption(rep: EnergyReport, prev?: EnergyReport) {
  const labels = rep.rows.map((r) => periodLabel(rep.period, r.date));
  const line = (name: string, data: (number | null)[], color: string, dashed = false) => ({
    type: 'line',
    name,
    symbol: 'circle',
    symbolSize: 8,
    connectNulls: false,
    lineStyle: { width: 2, color, type: dashed ? 'dashed' : 'solid' },
    itemStyle: { color },
    data,
  });
  const series = [
    line('Self-sufficiency', rep.rows.map((r) => r.self_sufficiency_pct), cssVar('--battery')),
    line('Self-consumption', rep.rows.map((r) => r.self_consumption_pct), cssVar('--solar')),
  ];
  if (prev) {
    series.push(
      line('Self-sufficiency (previous)', rep.rows.map((_, i) => prev.rows[i]?.self_sufficiency_pct ?? null), cssVar('--battery'), true),
    );
  }
  return {
    grid: { left: 56, right: 16, top: 36, bottom: 28 },
    legend: { ...legendBase(), right: 0 },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      valueFormatter: (v: number | null) => fmtPct(v),
    },
    xAxis: { type: 'category', data: labels, ...axisStyle() },
    yAxis: { type: 'value', name: '%', min: 0, max: 100, ...axisStyle() },
    series,
  };
}

function calendarOption(rep: EnergyReport, field: 'consumption' | 'generation') {
  const data = rep.rows.filter((r) => r[field] !== null).map((r) => [r.date, r[field]] as [string, number]);
  const max = Math.max(1, ...data.map((d) => d[1]));
  const from = rep.rows[0]?.date ?? todayLocal();
  const to = rep.rows[rep.rows.length - 1]?.date ?? todayLocal();
  const color = field === 'generation' ? cssVar('--solar') : cssVar('--load');
  return {
    tooltip: {
      ...tooltipBase(),
      formatter: (p: { value: [string, number] }) =>
        `${escapeHtml(periodLabel('day', p.value[0]))} ${p.value[0].slice(0, 4)}<br/><b>${fmtKwh(p.value[1])}</b>`,
    },
    visualMap: {
      min: 0,
      max: Math.ceil(max),
      calculable: false,
      orient: 'horizontal',
      left: 'center',
      bottom: 0,
      itemHeight: 120,
      textStyle: { color: cssVar('--muted') },
      inRange: { color: [cssVar('--panel-2'), color] },
      formatter: (v: number) => `${v.toFixed(0)} kWh`,
    },
    calendar: {
      range: [from, to],
      top: 24,
      left: 40,
      right: 16,
      cellSize: ['auto', 14],
      itemStyle: { color: cssVar('--bg'), borderColor: cssVar('--panel'), borderWidth: 2 },
      splitLine: { lineStyle: { color: cssVar('--border') } },
      dayLabel: { color: cssVar('--muted'), firstDay: 1, nameMap: 'en' },
      monthLabel: { color: cssVar('--muted') },
      yearLabel: { show: false },
    },
    series: [{ type: 'heatmap', coordinateSystem: 'calendar', data }],
  };
}

// ---- table ----

const COLS: { key: keyof EnergyRow; label: string; pct?: boolean }[] = [
  { key: 'generation', label: 'Generation' },
  { key: 'consumption', label: 'Consumption' },
  { key: 'import', label: 'Import' },
  { key: 'export', label: 'Export' },
  { key: 'self_consumption_kwh', label: 'Self-used' },
  { key: 'pv1', label: 'PV1' },
  { key: 'pv2', label: 'PV2' },
  { key: 'self_consumption_pct', label: 'Self-cons.', pct: true },
  { key: 'self_sufficiency_pct', label: 'Self-suff.', pct: true },
];

function cell(r: EnergyRow, c: (typeof COLS)[number]) {
  const v = r[c.key] as number | null;
  if (v === null) return '–';
  return c.pct ? fmtPct(v) : v.toFixed(1);
}

function ReportTable({ rep }: { rep: EnergyReport }) {
  const hasBattery = rep.totals.charge !== null || rep.totals.discharge !== null;
  const cols: (typeof COLS)[number][] = hasBattery
    ? [...COLS.slice(0, 4), { key: 'charge', label: 'Charge' }, { key: 'discharge', label: 'Discharge' }, ...COLS.slice(4)]
    : COLS;
  return (
    <div className="hs-table" style={{ maxHeight: 480 }}>
      <table className="sticky-first nowrap">
        <thead>
          <tr>
            <th>Period</th>
            {cols.map((c) => (
              <th key={c.key} className="num">
                {c.label}
                {!c.pct && <span className="muted"> kWh</span>}
              </th>
            ))}
            <th className="num">Peak W</th>
          </tr>
        </thead>
        <tbody>
          {[...rep.rows].reverse().map((r) => (
            <tr key={r.date}>
              <td>{periodLabel(rep.period, r.date)}{rep.period === 'day' || rep.period === 'week' ? ` ${r.date.slice(0, 4)}` : ''}</td>
              {cols.map((c) => (
                <td key={c.key} className="num">
                  {cell(r, c)}
                </td>
              ))}
              <td className="num">{r.peak_power_w === null ? '–' : Math.round(r.peak_power_w)}</td>
            </tr>
          ))}
        </tbody>
        <tfoot>
          <tr style={{ fontWeight: 700 }}>
            <td>Total</td>
            {cols.map((c) => (
              <td key={c.key} className="num">
                {cell(rep.totals, c)}
              </td>
            ))}
            <td className="num">{rep.totals.peak_power_w === null ? '–' : Math.round(rep.totals.peak_power_w)}</td>
          </tr>
        </tfoot>
      </table>
    </div>
  );
}

// ---- page ----

const validDate = (s: string) => s === '' || (/^\d{4}-\d{2}-\d{2}$/.test(s) && s >= '2000-01-01' && s < '2100-01-01');

export default function ReportsPage() {
  const today = todayLocal();
  const [period, setPeriod] = useState<Period>('day');
  const [range, setRange] = useState(() => defaultRange('day', today));
  const [compare, setCompare] = useState(false);
  const [stacked, setStacked] = useState(false);
  const [calField, setCalField] = useState<'consumption' | 'generation'>('consumption');

  // Only complete, plausible dates are sent (the date inputs report half-typed years too).
  const lastValid = useRef(range);
  if (validDate(range.from) && validDate(range.to)) lastValid.current = range;
  const eff = lastValid.current;
  const query: RangeQuery = { period, from: eff.from || undefined, to: eff.to || undefined };
  const key = `${period}|${eff.from}|${eff.to}`;
  const summary = useAsync(() => reportsApi.summary(), [], 5 * 60_000);
  // Replies are tagged with their request so a late reply for an older range is ignored.
  const report = useAsync(() => reportsApi.energy(query).then((r) => ({ key, r })), [key], 5 * 60_000);
  const rep = report.data?.key === key ? report.data.r : undefined;
  const prevRange = useMemo(() => {
    if (!compare || !rep?.rows.length) return undefined;
    return previousRange(period, rep.rows[0].date, eff.to || today);
  }, [compare, rep, period, eff.to, today]);
  const prevKey = prevRange ? `${period}|${prevRange.from}|${prevRange.to}` : '';
  const prev = useAsync(
    () => (prevRange ? reportsApi.energy({ period, ...prevRange }).then((r) => ({ key: prevKey, r })) : Promise.resolve(undefined)),
    [prevKey],
  );
  const calendar = useAsync(() => reportsApi.energy({ period: 'day', from: addDays(today, -364), to: today }), [today], 15 * 60_000);

  const prevRep = compare && prevKey && prev.data?.key === prevKey ? prev.data.r : undefined;
  const bars = useMemo(() => (rep ? barOption(rep, prevRep, stacked) : undefined), [rep, prevRep, stacked]);
  const pct = useMemo(() => (rep ? pctOption(rep, prevRep) : undefined), [rep, prevRep]);
  const cal = useMemo(() => (calendar.data ? calendarOption(calendar.data, calField) : undefined), [calendar.data, calField]);

  const scrollToEnd = useCallback((el: HTMLDivElement | null) => {
    if (el) el.scrollLeft = el.scrollWidth;
  }, []);
  const choosePeriod = (p: Period) => {
    setPeriod(p);
    setRange(defaultRange(p, today));
  };
  const empty = rep && rep.rows.every((r) => r.generation === null && r.consumption === null);

  return (
    <div className="page">
      <h1>Energy</h1>
      <p className="muted" style={{ marginTop: 0 }}>
        Daily, weekly and monthly totals. See also <Link to="/reports/daynight">day vs night</Link>,{' '}
        <Link to="/forecast">forecast</Link> and <Link to="/costs">costs &amp; savings</Link>.
      </p>
      {summary.error && <p className="error">{summary.error}</p>}
      <SummaryTiles summary={summary.data} />

      <div className="toolbar">
        <div role="group" aria-label="Period" className="seg">
          {PERIODS.map((p) => (
            <button key={p.id} className={p.id === period ? 'primary' : undefined} onClick={() => choosePeriod(p.id)}>
              {p.label}
            </button>
          ))}
        </div>
        <label style={{ flexDirection: 'row', alignItems: 'center' }}>
          From
          <input type="date" value={range.from} max={range.to || today} onChange={(e) => setRange({ ...range, from: e.target.value })} />
        </label>
        <label style={{ flexDirection: 'row', alignItems: 'center' }}>
          To
          <input type="date" value={range.to} max={today} onChange={(e) => setRange({ ...range, to: e.target.value })} />
        </label>
        <select
          aria-label="Preset range"
          value=""
          onChange={(e) => {
            const p = presets(today).find((x) => x.label === e.target.value);
            if (p) {
              setPeriod(p.period);
              setRange({ from: p.from, to: p.to });
            }
          }}
        >
          <option value="">Presets…</option>
          {presets(today).map((p) => (
            <option key={p.label}>{p.label}</option>
          ))}
        </select>
        <label style={{ flexDirection: 'row', alignItems: 'center' }}>
          <input type="checkbox" checked={compare} onChange={(e) => setCompare(e.target.checked)} />
          Compare with previous
        </label>
        <label style={{ flexDirection: 'row', alignItems: 'center' }}>
          <input type="checkbox" checked={stacked} onChange={(e) => setStacked(e.target.checked)} />
          Stacked
        </label>
        <a href={reportsApi.csvUrl(query)} download>
          <button type="button">Download CSV</button>
        </a>
        {report.loading && <span className="muted">Loading…</span>}
      </div>
      {report.error && <p className="error">{report.error}</p>}
      {rep && (
        <p className="muted" style={{ marginTop: '-0.5rem' }}>
          {rep.rows.length} {period}
          {rep.rows.length === 1 ? '' : 's'} · totals: generated {fmtKwh(rep.totals.generation)}, used {fmtKwh(rep.totals.consumption)},
          imported {fmtKwh(rep.totals.import)}, exported {fmtKwh(rep.totals.export)}, self-sufficiency {fmtPct(rep.totals.self_sufficiency_pct)}
          {prevRep && <> · previous: generated {fmtKwh(prevRep.totals.generation)}, used {fmtKwh(prevRep.totals.consumption)}</>}
          {' '}· times in {rep.tz}
        </p>
      )}
      {empty && <p className="muted">No energy data in this range yet.</p>}

      {bars && (
        <div className="card" style={{ marginBottom: '1rem' }}>
          <h2>Generation, consumption and grid</h2>
          <EChart option={bars} style={{ height: 340 }} />
        </div>
      )}
      {pct && (
        <div className="card" style={{ marginBottom: '1rem' }}>
          <h2>Self-sufficiency</h2>
          <EChart option={pct} style={{ height: 200 }} />
        </div>
      )}

      <div className="card" style={{ marginBottom: '1rem' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: '0.5rem 0.75rem', flexWrap: 'wrap' }}>
          <h2 style={{ margin: 0, flex: 1, minWidth: '12rem' }}>Daily {calField} (last 12 months)</h2>
          <div role="group" aria-label="Calendar value" className="seg">
            {(['consumption', 'generation'] as const).map((f) => (
              <button key={f} className={f === calField ? 'primary' : undefined} onClick={() => setCalField(f)}>
                {f === 'consumption' ? 'Consumption' : 'Generation'}
              </button>
            ))}
          </div>
        </div>
        {calendar.error && <p className="error">{calendar.error}</p>}
        {cal && (
          // A year of day cells is too narrow on phones: the calendar keeps a minimum width and scrolls,
          // starting at the most recent months.
          <div className="table-scroll" ref={scrollToEnd}>
            <div style={{ minWidth: 640 }}>
              <EChart option={cal} style={{ height: 180 }} />
            </div>
          </div>
        )}
      </div>

      {rep && (
        <div className="card">
          <h2>Table</h2>
          <ReportTable rep={rep} />
        </div>
      )}
    </div>
  );
}
