// Live view (unit 8, the home page): power flow, key figures, phases, PV strings, today's chart and
// every latest value, updated live over the /api/live/ws WebSocket (polling fallback).
import { useEffect, useMemo, useState } from 'react';
import '../widgets';
import { getWidget, WidgetFrame } from '../widgets';
import { useTagMeta } from '../widgets/lib/data';
import { formatAge, formatKWh, formatValue } from '../widgets/lib/format';
import type { TimeRange, WidgetDef } from '../api/types';
import { useAsync } from '../api/hooks';
import { reportsApi } from './ReportsApi';
import LiveFlow from './LiveFlow';
import LiveTable from './LiveTable';
import { gridFlow, localMidnight, selfSufficiency, useLiveFeed, val, type CollectorStatus, type LatestMap, type LiveFeed } from './LiveData';
import './Live.css';

function useNow(ms = 1000): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

function ConnBadge({ feed }: { feed: LiveFeed }) {
  const now = useNow();
  if (feed.conn === 'live') return <span className="live-pill ok" title="WebSocket connected">● Live</span>;
  if (feed.conn === 'connecting') return <span className="live-pill">● Connecting…</span>;
  const s = feed.retryAt ? Math.max(0, Math.ceil((feed.retryAt - now) / 1000)) : 0;
  return (
    <span className="live-pill warn" title="WebSocket down; polling every 5 s meanwhile">
      ● Reconnecting{s > 0 ? ` in ${s}s` : '…'} (polling)
    </span>
  );
}

function CollectorLine({ status }: { status: CollectorStatus | null }) {
  const now = useNow();
  if (!status) return <span className="muted">Collector status unknown</span>;
  const age = status.last_poll ? formatAge(status.last_poll, now) : undefined;
  const stale = status.last_poll ? now - Date.parse(status.last_poll) > 120_000 : true;
  return (
    <span className="live-collector">
      <span className={`live-dot ${status.connected ? (stale ? 'warn' : 'ok') : 'bad'}`} />
      {status.connected ? 'Inverter connected' : 'Inverter disconnected'}
      {status.simulator && <span className="live-chip">simulator</span>}
      {age && <span className={stale ? 'warn-text' : 'muted'}> · last poll {age} ago</span>}
      {status.poll_ms !== undefined && <span className="muted"> · {status.poll_ms} ms</span>}
      {status.last_error && <span className="error"> · {status.last_error}</span>}
    </span>
  );
}

function Tile({ label, value, sub, color }: { label: string; value: string; sub?: string; color?: string }) {
  return (
    <div className="live-tile" style={color ? { borderTopColor: color } : undefined}>
      <div className="live-tile-label">{label}</div>
      <div className="live-tile-value">{value}</div>
      {sub && <div className="live-tile-sub muted">{sub}</div>}
    </div>
  );
}

const W = (v: number | undefined) => formatValue(v, 'W');

interface Today {
  generation?: number;
  consumption?: number;
  import?: number;
  export?: number;
  selfSufficiency?: number;
  source: 'summary' | 'tags';
}

/** Today's energy from /api/energy/summary, falling back to the *_today tags (e.g. 404 before unit 5). */
function useToday(values: LatestMap): Today {
  const summary = useAsync(() => reportsApi.summary(), [], 60_000);
  const t = summary.data?.today;
  const nz = (v: number | null | undefined) => (v === null ? undefined : v);
  if (t && !summary.error) {
    return {
      generation: nz(t.generation) ?? val(values, 'gen_today'),
      consumption: nz(t.consumption) ?? val(values, 'load_today'),
      import: nz(t.import) ?? val(values, 'import_today'),
      export: nz(t.export) ?? val(values, 'export_today'),
      selfSufficiency: nz(t.self_sufficiency_pct),
      source: 'summary',
    };
  }
  const consumption = val(values, 'load_today');
  const imp = val(values, 'import_today');
  return {
    generation: val(values, 'gen_today'),
    consumption,
    import: imp,
    export: val(values, 'export_today'),
    selfSufficiency: selfSufficiency(consumption, imp),
    source: 'tags',
  };
}

function Tiles({ values }: { values: LatestMap }) {
  const today = useToday(values);
  const grid = gridFlow(values);
  const eff = val(values, 'inverter_efficiency');
  const temp = val(values, 'inverter_temp');
  return (
    <div className="live-tiles">
      <Tile label="Solar now" value={W(val(values, 'pv_power'))} sub={`AC ${W(val(values, 'ac_power'))}`} color="var(--solar)" />
      <Tile label="Load now" value={W(val(values, 'load_power'))} color="var(--load)" />
      <Tile
        label={grid === undefined ? 'Grid' : grid < 0 ? 'Exporting' : 'Importing'}
        value={grid === undefined ? '–' : W(Math.abs(grid))}
        sub={grid === undefined ? undefined : `import ${W(val(values, 'grid_import_power'))} · export ${W(val(values, 'grid_export_power'))}`}
        color="var(--grid)"
      />
      <Tile label="Generated today" value={formatKWh(today.generation)} color="var(--solar)" />
      <Tile label="Consumed today" value={formatKWh(today.consumption)} color="var(--load)" />
      <Tile label="Imported today" value={formatKWh(today.import)} color="var(--grid)" />
      <Tile label="Exported today" value={formatKWh(today.export)} color="var(--grid)" />
      <Tile label="Self-sufficiency today" value={formatValue(today.selfSufficiency, '%', 0)} color="var(--battery)" />
      <Tile label="Inverter temp" value={formatValue(temp, '°C', 1)} sub={val(values, 'ipm_temp') !== undefined ? `IPM ${formatValue(val(values, 'ipm_temp'), '°C', 1)}` : undefined} />
      {eff !== undefined && <Tile label="Inverter efficiency" value={formatValue(eff, '%', 1)} />}
    </div>
  );
}

function PhasePanel({ values }: { values: LatestMap }) {
  const ph = [1, 2, 3];
  const lines: [string, string][] = [
    ['L1–L2', 'l12_voltage'],
    ['L2–L3', 'l23_voltage'],
    ['L3–L1', 'l31_voltage'],
  ];
  return (
    <div className="card">
      <h2>Grid phases</h2>
      <table className="live-mini">
        <thead>
          <tr>
            <th />
            <th className="num">Voltage</th>
            <th className="num">Current</th>
            <th className="num">Power</th>
          </tr>
        </thead>
        <tbody>
          {ph.map((n) => (
            <tr key={n}>
              <th>L{n}</th>
              <td className="num">{formatValue(val(values, `l${n}_voltage`), 'V', 1)}</td>
              <td className="num">{formatValue(val(values, `l${n}_current`), 'A', 1)}</td>
              <td className="num">{formatValue(val(values, `l${n}_power`), 'VA')}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="live-kv">
        <span>
          Frequency <b>{formatValue(val(values, 'grid_frequency'), 'Hz', 2)}</b>
        </span>
        {lines.map(([label, key]) => (
          <span key={key}>
            {label} <b>{formatValue(val(values, key), 'V', 1)}</b>
          </span>
        ))}
      </div>
    </div>
  );
}

function StringsPanel({ values }: { values: LatestMap }) {
  return (
    <div className="card">
      <h2>PV strings</h2>
      <table className="live-mini">
        <thead>
          <tr>
            <th />
            <th className="num">Voltage</th>
            <th className="num">Current</th>
            <th className="num">Power</th>
          </tr>
        </thead>
        <tbody>
          {[1, 2].map((n) => (
            <tr key={n}>
              <th>PV{n}</th>
              <td className="num">{formatValue(val(values, `pv${n}_voltage`), 'V', 1)}</td>
              <td className="num">{formatValue(val(values, `pv${n}_current`), 'A', 2)}</td>
              <td className="num">{W(val(values, `pv${n}_power`))}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <div className="live-kv">
        <span>
          Total DC <b>{W(val(values, 'pv_power'))}</b>
        </span>
        {val(values, 'pv1_energy_today') !== undefined && (
          <span>
            Today PV1 <b>{formatKWh(val(values, 'pv1_energy_today'))}</b> · PV2 <b>{formatKWh(val(values, 'pv2_energy_today'))}</b>
          </span>
        )}
      </div>
    </div>
  );
}

const TODAY_TAGS = ['pv_power', 'load_power', 'grid_export_power', 'grid_import_power'];

function TodayChart() {
  const now = useNow(60_000);
  const midnight = localMidnight(now);
  const range: TimeRange = useMemo(() => ({ from: midnight, to: 'now' }), [midnight]);
  const def: WidgetDef = useMemo(
    () => ({ id: 'live-today', type: 'line', title: 'Today', tags: TODAY_TAGS, x: 0, y: 0, w: 12, h: 4, options: { style: 'line', refresh_s: 60 } }),
    [],
  );
  const Line = getWidget('line')?.component;
  return (
    <div className="live-chart">
      <WidgetFrame title="Power today">{Line ? <Line def={def} range={range} /> : <div className="muted">Line widget unavailable</div>}</WidgetFrame>
    </div>
  );
}

export default function LivePage() {
  const feed = useLiveFeed();
  const meta = useTagMeta();
  const { values } = feed;
  // Battery node only when its power tags are enabled and have data (none on this install by default).
  const battery = ['battery_charge_power', 'battery_discharge_power'].some(
    (k) => values.has(k) && (meta?.get(k)?.enabled ?? false),
  );
  return (
    <div className="page live">
      <div className="live-head">
        <h1>Live</h1>
        <ConnBadge feed={feed} />
        <CollectorLine status={feed.status} />
        {feed.error && feed.conn !== 'live' && <span className="error">{feed.error}</span>}
      </div>
      <div className="live-top">
        <div className="card live-flow-card">
          <LiveFlow values={values} battery={battery} />
        </div>
        <Tiles values={values} />
      </div>
      <div className="live-panels">
        <PhasePanel values={values} />
        <StringsPanel values={values} />
      </div>
      <TodayChart />
      <LiveTable values={values} meta={meta} />
    </div>
  );
}
