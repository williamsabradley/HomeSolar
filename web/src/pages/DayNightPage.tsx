import { type FormEvent, type ReactNode, useMemo, useState } from 'react';
import { Link } from 'react-router-dom';
import EChart from '../components/EChart';
import { useAsync } from '../api/hooks';
import { formatKWh, formatValue } from '../widgets/lib/format';
import {
  clampForProfile,
  dayNightApi,
  type DnPeriod,
  type DnReport,
  type DnRow,
  fmtNum,
  type PresetId,
  PRESETS,
  presetRange,
} from './DayNightApi';
import { dnColors, heatmapOption, nightTrendOption, periodBarsOption, profileOption, sourcesDonutOption } from './DayNightCharts';

const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e));
const todayStr = () => {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
};

function Tile({ label, value, sub, color }: { label: string; value: string; sub?: string; color: string }) {
  return (
    <div className="card" style={{ borderTop: `3px solid ${color}` }}>
      <div className="muted" style={{ fontSize: '0.85rem' }}>
        {label}
      </div>
      <div style={{ fontSize: '1.5rem', fontWeight: 600, margin: '0.25rem 0' }}>{value}</div>
      {sub && (
        <div className="muted" style={{ fontSize: '0.8rem' }}>
          {sub}
        </div>
      )}
    </div>
  );
}

function Panel({ title, children, height = 300, right }: { title: string; children: ReactNode; height?: number; right?: ReactNode }) {
  return (
    <div className="card" style={{ display: 'flex', flexDirection: 'column', minWidth: 0 }}>
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: '0.5rem' }}>
        <h2 style={{ margin: 0 }}>{title}</h2>
        {right}
      </div>
      <div style={{ height, marginTop: '0.5rem' }}>{children}</div>
    </div>
  );
}

function Tiles({ rep }: { rep: DnReport }) {
  const t = rep.totals;
  return (
    <div className="grid-cards" style={{ gridTemplateColumns: 'repeat(auto-fill, minmax(190px, 1fr))', marginBottom: '1rem' }}>
      <Tile
        label="Solar supplied to house"
        value={formatKWh(t.solar_to_home)}
        sub={t.solar_fraction_pct !== null ? `${fmtNum(t.solar_fraction_pct)}% of consumption` : undefined}
        color="var(--solar)"
      />
      <Tile label="Day shortfall (grid by day)" value={formatKWh(t.day_shortfall)} sub={`over ${fmtNum(t.day_hours)} h of daylight`} color="var(--grid)" />
      <Tile
        label="Night consumption"
        value={formatKWh(t.night_load)}
        sub={`${formatKWh(t.night_shortfall)} from the grid · ${fmtNum(t.night_hours)} h`}
        color="var(--grid)"
      />
      <Tile label="Average night power" value={formatValue(t.avg_night_w, 'W')} sub={t.peak_night_w !== null ? `peak ${formatValue(t.peak_night_w, 'W')}` : undefined} color="var(--load)" />
      <Tile label="Base load (night p10)" value={formatValue(t.base_load_w, 'W')} sub="always-on devices" color="var(--load)" />
      <Tile
        label="Night covered by exports"
        value={t.night_covered_by_export_pct !== null ? `${fmtNum(t.night_covered_by_export_pct, 0)}%` : '–'}
        sub={`${formatKWh(t.export)} exported vs ${formatKWh(t.night_load)} used at night`}
        color="var(--battery)"
      />
    </div>
  );
}

function RowsTable({ rep, csvUrl }: { rep: DnReport; csvUrl: string }) {
  const cols: { h: string; f: (r: DnRow | DnReport['totals']) => string }[] = [
    { h: 'Solar → home', f: (r) => fmtNum(r.solar_to_home, 2) },
    { h: 'Day load', f: (r) => fmtNum(r.day_load, 2) },
    { h: 'Grid by day', f: (r) => fmtNum(r.day_shortfall, 2) },
    { h: 'Night load', f: (r) => fmtNum(r.night_load, 2) },
    { h: 'Grid at night', f: (r) => fmtNum(r.night_shortfall, 2) },
    { h: 'Exported', f: (r) => fmtNum(r.export, 2) },
    { h: 'Solar %', f: (r) => fmtNum(r.solar_fraction_pct) },
    { h: 'Night covered %', f: (r) => fmtNum(r.night_covered_by_export_pct, 0) },
    { h: 'Day h', f: (r) => fmtNum(r.day_hours) },
    { h: 'Avg night W', f: (r) => fmtNum(r.avg_night_w, 0) },
    { h: 'Peak night W', f: (r) => fmtNum(r.peak_night_w, 0) },
    { h: 'Base W', f: (r) => fmtNum(r.base_load_w, 0) },
  ];
  return (
    <div className="card" style={{ overflowX: 'auto' }}>
      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
        <h2 style={{ margin: 0 }}>Table (kWh)</h2>
        <a href={csvUrl} download>
          Download CSV
        </a>
      </div>
      <table style={{ marginTop: '0.5rem', fontVariantNumeric: 'tabular-nums' }}>
        <thead>
          <tr>
            <th>{rep.period === 'day' ? 'Day' : rep.period === 'week' ? 'Week of' : 'Month'}</th>
            {cols.map((c) => (
              <th key={c.h} style={{ textAlign: 'right' }}>
                {c.h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rep.rows.map((r) => (
            <tr key={r.start}>
              <td>{r.label}</td>
              {cols.map((c) => (
                <td key={c.h} style={{ textAlign: 'right' }}>
                  {c.f(r)}
                </td>
              ))}
            </tr>
          ))}
          <tr style={{ fontWeight: 600 }}>
            <td>Total</td>
            {cols.map((c) => (
              <td key={c.h} style={{ textAlign: 'right' }}>
                {c.f(rep.totals)}
              </td>
            ))}
          </tr>
        </tbody>
      </table>
    </div>
  );
}

function ThresholdEditor({ value, onSaved }: { value: number; onSaved: () => void }) {
  const [v, setV] = useState(String(value));
  const [msg, setMsg] = useState<string>();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const n = Number(v);
    if (v.trim() === '' || !Number.isFinite(n) || n < 0) return setMsg('Enter a number of watts (0 or more)');
    dayNightApi
      .saveSettings({ pv_threshold_w: n })
      .then(() => {
        setMsg('Saved');
        onSaved();
      })
      .catch((err: unknown) => setMsg(errMsg(err)));
  };
  return (
    <form onSubmit={submit} style={{ display: 'flex', gap: '0.4rem', alignItems: 'flex-end' }}>
      <label title="A time bucket counts as day when the average panel (PV) power is above this">
        Day when PV &gt; (W)
        <input type="number" min={0} step={10} value={v} onChange={(e) => setV(e.target.value)} style={{ width: 90 }} />
      </label>
      <button type="submit">Apply</button>
      {msg && <span className="muted">{msg}</span>}
    </form>
  );
}

export default function DayNightPage() {
  const [period, setPeriod] = useState<DnPeriod>('day');
  const [preset, setPreset] = useState<PresetId>('30d');
  const [custom, setCustom] = useState({ from: '', to: todayStr() });
  const [slot, setSlot] = useState<15 | 30 | 60>(30);
  const [hmMetric, setHmMetric] = useState<'load' | 'import'>('load');
  const [rev, setRev] = useState(0);

  const range = useMemo(() => presetRange(preset, new Date(), custom), [preset, custom, rev]); // eslint-disable-line react-hooks/exhaustive-deps
  const key = `${range.from}|${range.to}|${rev}`;
  const profRange = useMemo(() => clampForProfile(range, Date.now()), [key]); // eslint-disable-line react-hooks/exhaustive-deps

  const rep = useAsync(() => dayNightApi.report(period, range), [period, key]);
  // The night trend is always per day.
  const daily = useAsync(() => (period === 'day' ? Promise.resolve(undefined) : dayNightApi.report('day', range)), [period, key]);
  const prof = useAsync(() => dayNightApi.profile(profRange, slot), [slot, key]);
  const heat = useAsync(() => dayNightApi.heatmap(profRange), [key]);
  const settings = useAsync(() => dayNightApi.settings(), [rev]);

  const c = useMemo(() => dnColors(), []);
  const r = rep.data;
  const dayRows = period === 'day' ? r?.rows : daily.data?.rows;
  const bars = useMemo(() => (r ? periodBarsOption(r, c) : {}), [r, c]);
  const donut = useMemo(() => (r ? sourcesDonutOption(r, c) : {}), [r, c]);
  const profile = useMemo(() => (prof.data ? profileOption(prof.data, c) : {}), [prof.data, c]);
  const heatmap = useMemo(() => (heat.data ? heatmapOption(heat.data, hmMetric, c) : {}), [heat.data, hmMetric, c]);
  const trend = useMemo(() => (dayRows ? nightTrendOption(dayRows, c) : {}), [dayRows, c]);

  const empty = r && r.rows.length === 0;
  const fewDays = (dayRows?.length ?? 0) > 0 && (dayRows?.length ?? 0) < 3;
  const heatH = Math.max(220, Math.min(900, (heat.data?.dates.length ?? 7) * 18 + 70));

  return (
    <div className="page">
      <div style={{ display: 'flex', alignItems: 'baseline', gap: '1rem', flexWrap: 'wrap' }}>
        <h1>Day vs night</h1>
        <Link to="/reports">← Energy reports</Link>
      </div>
      <p className="muted" style={{ marginTop: 0 }}>
        How much of the house's consumption the solar covered during the day, and how much came from the grid by day and at night. With no battery,
        night-time consumption is drawn from the grid.
      </p>

      <div className="toolbar" style={{ alignItems: 'flex-end' }}>
        <label>
          Group by
          <select value={period} onChange={(e) => setPeriod(e.target.value as DnPeriod)}>
            <option value="day">Day</option>
            <option value="week">Week</option>
            <option value="month">Month</option>
          </select>
        </label>
        <label>
          Range
          <select value={preset} onChange={(e) => setPreset(e.target.value as PresetId)}>
            {PRESETS.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
          </select>
        </label>
        {preset === 'custom' && (
          <>
            <label>
              From
              <input type="date" value={custom.from} onChange={(e) => setCustom({ ...custom, from: e.target.value })} />
            </label>
            <label>
              To
              <input type="date" value={custom.to} onChange={(e) => setCustom({ ...custom, to: e.target.value })} />
            </label>
          </>
        )}
        <button onClick={() => setRev((x) => x + 1)} title="Reload">
          Refresh
        </button>
        <div style={{ flex: 1 }} />
        {settings.data && <ThresholdEditor key={settings.data.pv_threshold_w} value={settings.data.pv_threshold_w} onSaved={() => setRev((x) => x + 1)} />}
      </div>

      {rep.error && <p className="error">{rep.error}</p>}
      {!r && rep.loading && <p className="muted">Loading…</p>}
      {empty && (
        <div className="card">
          <h2>No data in this range yet</h2>
          <p className="muted">
            This report needs the <code>load_power</code>, <code>grid_import_power</code>, <code>grid_export_power</code> and <code>pv_power</code>/
            <code>ac_power</code> tags. Pick a range that includes collected data, or check back after the collector has run for a day.
          </p>
        </div>
      )}
      {r && !empty && (
        <>
          {fewDays && (
            <p className="muted">
              Only {dayRows?.length} day{dayRows?.length === 1 ? '' : 's'} of data so far: averages and the base load become more meaningful after a week
              or more.
            </p>
          )}
          <Tiles rep={r} />
          <div style={{ display: 'grid', gridTemplateColumns: 'minmax(0, 2fr) minmax(260px, 1fr)', gap: '1rem', marginBottom: '1rem' }}>
            <Panel title={`Where the energy came from, per ${r.period}`}>
              <EChart option={bars} />
            </Panel>
            <Panel title="Where your house's power came from">
              <EChart option={donut} />
            </Panel>
          </div>
          <div style={{ marginBottom: '1rem' }}>
            <Panel
              title={`Average day${prof.data ? ` (${prof.data.days} day${prof.data.days === 1 ? '' : 's'})` : ''}`}
              right={
                <select value={slot} onChange={(e) => setSlot(Number(e.target.value) as 15 | 30 | 60)}>
                  <option value={15}>15 min</option>
                  <option value={30}>30 min</option>
                  <option value={60}>1 hour</option>
                </select>
              }
            >
              {prof.error ? <p className="error">{prof.error}</p> : <EChart option={profile} />}
            </Panel>
          </div>
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fit, minmax(420px, 1fr))', gap: '1rem', marginBottom: '1rem' }}>
            <Panel title="Night consumption trend">
              {daily.error ? <p className="error">{daily.error}</p> : <EChart option={trend} />}
            </Panel>
            <Panel
              title="Consumption by hour"
              height={heatH}
              right={
                <select value={hmMetric} onChange={(e) => setHmMetric(e.target.value as 'load' | 'import')}>
                  <option value="load">House load</option>
                  <option value="import">Grid import</option>
                </select>
              }
            >
              {heat.error ? <p className="error">{heat.error}</p> : <EChart option={heatmap} />}
            </Panel>
          </div>
          <RowsTable rep={r} csvUrl={dayNightApi.csvUrl(period, range)} />
          <p className="muted" style={{ fontSize: '0.8rem' }}>
            Read from the {r.tier} tier ({r.bucket_s / 60}-minute averages). A bucket counts as day when the average PV power is above {r.pv_threshold_w} W.
            Solar → home = AC output − export (capped at the house load). Times are in {r.tz}.
          </p>
        </>
      )}
    </div>
  );
}
