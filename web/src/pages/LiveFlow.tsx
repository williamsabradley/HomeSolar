// Animated power-flow diagram for the live page: PV → Inverter → Home / Grid (and Battery if fitted).
import { formatValue } from '../widgets/lib/format';
import { flowDuration, gridFlow, gridLabel, val, type LatestMap } from './LiveData';

interface Pt {
  x: number;
  y: number;
}

const R = 48;
const POS: Record<'pv' | 'inv' | 'home' | 'grid' | 'bat', Pt> = {
  pv: { x: 300, y: 62 },
  inv: { x: 300, y: 200 },
  home: { x: 515, y: 200 },
  grid: { x: 85, y: 200 },
  bat: { x: 300, y: 338 },
};

/** Segment between two node rims (so the line does not run under the circles). */
function rim(a: Pt, b: Pt): [Pt, Pt] {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len = Math.hypot(dx, dy) || 1;
  const ux = dx / len;
  const uy = dy / len;
  return [
    { x: a.x + ux * (R + 4), y: a.y + uy * (R + 4) },
    { x: b.x - ux * (R + 4), y: b.y - uy * (R + 4) },
  ];
}

/** A link from `a` to `b`; `w` > 0 flows a→b, < 0 flows b→a. */
function Link({ a, b, w, color }: { a: Pt; b: Pt; w: number | undefined; color: string }) {
  const forward = (w ?? 0) >= 0;
  const [p, q] = forward ? rim(a, b) : rim(b, a);
  const dur = flowDuration(w);
  const width = 2 + Math.min(5, Math.abs(w ?? 0) / 1500);
  return (
    <g>
      <line x1={p.x} y1={p.y} x2={q.x} y2={q.y} stroke="var(--border)" strokeWidth={width + 2} strokeLinecap="round" />
      {dur > 0 && (
        <line
          className="live-flow-dash"
          x1={p.x}
          y1={p.y}
          x2={q.x}
          y2={q.y}
          stroke={color}
          strokeWidth={width}
          strokeLinecap="round"
          style={{ animationDuration: `${dur}s` }}
        />
      )}
    </g>
  );
}

function Node({
  at,
  color,
  label,
  value,
  sub,
  icon,
}: {
  at: Pt;
  color: string;
  label: string;
  value: string;
  sub?: string[];
  icon: string;
}) {
  return (
    <g>
      <circle cx={at.x} cy={at.y} r={R} fill="var(--panel-2)" stroke={color} strokeWidth={3} />
      <text x={at.x} y={at.y - 14} textAnchor="middle" fontSize="19" aria-hidden>
        {icon}
      </text>
      <text x={at.x} y={at.y + 10} textAnchor="middle" fontSize="18" fontWeight={700} fill="var(--text)">
        {value}
      </text>
      <text x={at.x} y={at.y + 29} textAnchor="middle" fontSize="12.5" fill="var(--muted)">
        {label}
      </text>
      {sub?.map((s, i) => (
        <text key={i} x={at.x} y={at.y + R + 17 + i * 15} textAnchor="middle" fontSize="13" fill="var(--muted)">
          {s}
        </text>
      ))}
    </g>
  );
}

const W = (v: number | undefined) => formatValue(v, 'W');

/** Battery is drawn only when its power tags are enabled and have data. */
export default function LiveFlow({ values, battery }: { values: LatestMap; battery: boolean }) {
  const pv = val(values, 'pv_power');
  const ac = val(values, 'ac_power');
  const load = val(values, 'load_power');
  const temp = val(values, 'inverter_temp');
  const grid = gridFlow(values);
  const pv1 = val(values, 'pv1_power');
  const pv2 = val(values, 'pv2_power');
  const charge = val(values, 'battery_charge_power') ?? 0;
  const discharge = val(values, 'battery_discharge_power') ?? 0;
  const batNet = charge - discharge; // + = charging (inverter → battery)
  const soc = val(values, 'battery_soc');

  const pvSub: string[] = [];
  if (pv1 !== undefined || pv2 !== undefined) pvSub.push(`PV1 ${W(pv1)} · PV2 ${W(pv2)}`);
  const invSub = temp !== undefined ? [`${formatValue(temp, '°C', 1)}`] : undefined;

  return (
    // Cropped close to the nodes so the diagram stays legible when scaled down to a phone's width.
    <svg className="live-flow" viewBox={battery ? '28 8 544 412' : '28 8 544 282'} role="img" aria-label="Power flow">
      <Link a={POS.pv} b={POS.inv} w={pv} color="var(--solar)" />
      <Link a={POS.inv} b={POS.home} w={load} color="var(--load)" />
      {/* grid > 0 = import: grid → inverter/home bus. */}
      <Link a={POS.grid} b={POS.inv} w={grid} color="var(--grid)" />
      {battery && <Link a={POS.inv} b={POS.bat} w={batNet} color="var(--battery)" />}

      <Node at={POS.pv} color="var(--solar)" icon="☀" label="Solar" value={W(pv)} />
      {/* PV string split sits to the right of the PV node. */}
      {pvSub.map((s) => (
        <text key={s} x={POS.pv.x + R + 10} y={POS.pv.y + 4} fontSize="13" fill="var(--muted)">
          {s}
        </text>
      ))}
      <Node at={POS.inv} color="var(--accent)" icon="⚡" label="Inverter" value={W(ac)} sub={invSub} />
      <Node at={POS.home} color="var(--load)" icon="⌂" label="Home" value={W(load)} />
      <Node
        at={POS.grid}
        color="var(--grid)"
        icon="⇄"
        label={gridLabel(grid)}
        value={grid === undefined ? '–' : W(Math.abs(grid))}
      />
      {battery && (
        <Node
          at={POS.bat}
          color="var(--battery)"
          icon="▮"
          label={batNet > 5 ? 'Charging' : batNet < -5 ? 'Discharging' : 'Battery'}
          value={W(Math.abs(batNet))}
          sub={soc !== undefined ? [`SOC ${formatValue(soc, '%', 0)}`] : undefined}
        />
      )}
    </svg>
  );
}
