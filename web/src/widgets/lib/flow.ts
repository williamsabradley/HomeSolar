// Energy-flow allocation for the sankey widget (pure, unit-tested).
//
// Sources: pv, grid (import), battery (discharge). Sinks: load, export (grid), charge (battery).
// Each source feeds sinks in a fixed priority order, which matches how a hybrid inverter dispatches:
//   pv      → load, then battery charge, then grid export
//   battery → load, then grid export
//   grid    → load, then battery charge
// Sources are visited pv, battery, grid. Whatever a source cannot place (measurement mismatch) is
// reported as `unallocated` rather than dropped silently.

export type FlowSource = 'pv' | 'battery' | 'grid';
export type FlowSink = 'load' | 'charge' | 'export';

export interface Flow {
  from: FlowSource;
  to: FlowSink;
  value: number;
}

const PRIORITY: Record<FlowSource, FlowSink[]> = {
  pv: ['load', 'charge', 'export'],
  battery: ['load', 'export'],
  grid: ['load', 'charge'],
};

const pos = (v: number | undefined) => (v !== undefined && Number.isFinite(v) && v > 0 ? v : 0);

export function allocateFlows(
  sources: Partial<Record<FlowSource, number>>,
  sinks: Partial<Record<FlowSink, number>>,
): { flows: Flow[]; unallocated: Partial<Record<FlowSource, number>> } {
  const need: Record<FlowSink, number> = { load: pos(sinks.load), charge: pos(sinks.charge), export: pos(sinks.export) };
  const flows: Flow[] = [];
  const unallocated: Partial<Record<FlowSource, number>> = {};
  for (const src of ['pv', 'battery', 'grid'] as FlowSource[]) {
    let left = pos(sources[src]);
    for (const sink of PRIORITY[src]) {
      if (left <= 0) break;
      const v = Math.min(left, need[sink]);
      if (v > 0) {
        flows.push({ from: src, to: sink, value: v });
        need[sink] -= v;
        left -= v;
      }
    }
    if (left > 1e-9) unallocated[src] = left;
  }
  return { flows, unallocated };
}

/** Standard tag keys per role (pv falls back to ac_power when pv_power is missing). */
export const DEFAULT_FLOW_TAGS: Record<FlowSource | FlowSink, string[]> = {
  pv: ['pv_power', 'ac_power'],
  grid: ['grid_import_power'],
  battery: ['battery_discharge_power'],
  load: ['load_power'],
  export: ['grid_export_power'],
  charge: ['battery_charge_power'],
};

/** Guess a tag key's flow role from its name. */
export function flowRole(key: string): FlowSource | FlowSink | undefined {
  const k = key.toLowerCase();
  if (/discharge/.test(k)) return 'battery';
  if (/charge/.test(k)) return 'charge';
  if (/export/.test(k)) return 'export';
  if (/import/.test(k)) return 'grid';
  if (/(^|_)(pv\d*|solar)(_|$)/.test(k) || k === 'ac_power') return 'pv';
  if (/(load|house|home|consumption)/.test(k)) return 'load';
  return undefined;
}

/**
 * Role → tag key: explicit options (e.g. options.pv = 'my_pv') first, then def.tags matched by name,
 * then the standard keys (the first one present in `available`, if given).
 */
export function resolveFlowTags(
  tags: string[],
  explicit: Partial<Record<FlowSource | FlowSink, string>>,
  available?: Set<string>,
): Record<FlowSource | FlowSink, string> {
  const out = {} as Record<FlowSource | FlowSink, string>;
  const fromTags: Partial<Record<FlowSource | FlowSink, string>> = {};
  for (const t of tags) {
    const r = flowRole(t);
    if (r && !fromTags[r]) fromTags[r] = t;
  }
  for (const role of Object.keys(DEFAULT_FLOW_TAGS) as (FlowSource | FlowSink)[]) {
    const dflts = DEFAULT_FLOW_TAGS[role];
    out[role] = explicit[role] || fromTags[role] || (available ? dflts.find((k) => available.has(k)) : undefined) || dflts[0];
  }
  return out;
}
