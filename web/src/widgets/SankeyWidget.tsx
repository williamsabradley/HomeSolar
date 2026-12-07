import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useLatest } from './lib/data';
import { formatValue } from './lib/format';
import { optStr } from './lib/options';
import { cssVar } from './lib/palette';
import { allocateFlows, resolveFlowTags, type FlowSink, type FlowSource } from './lib/flow';
import { escapeHtml, tooltipBase } from './lib/chart';
import { Editor, TextOpt } from './lib/editors';
import { WidgetState } from './lib/ui';

const NODE: Record<FlowSource | FlowSink, { name: string; color: string }> = {
  pv: { name: 'Solar', color: '--solar' },
  grid: { name: 'Grid import', color: '--grid' },
  battery: { name: 'Battery discharge', color: '--battery' },
  load: { name: 'Home', color: '--load' },
  export: { name: 'Grid export', color: '--grid' },
  charge: { name: 'Battery charge', color: '--battery' },
};

const ROLES = ['pv', 'grid', 'battery', 'load', 'export', 'charge'] as const;

/** Live energy flow: sources (PV, grid import, battery discharge) → sinks (home, export, battery charge). */
export default function SankeyWidget({ def }: WidgetProps) {
  const o = def.options;
  const latest = useLatest();
  const available = useMemo(() => (latest.data ? new Set(latest.data.keys()) : undefined), [latest.data]);
  const explicit = Object.fromEntries(ROLES.map((r) => [r, optStr(o, r, '')]));
  const roles = resolveFlowTags(def.tags, explicit, available);
  const unit = latest.data?.get(roles.load)?.unit || latest.data?.get(roles.pv)?.unit || 'W';
  const val = (r: FlowSource | FlowSink) => latest.data?.get(roles[r])?.value;
  const { flows, unallocated } = allocateFlows(
    { pv: val('pv'), grid: val('grid'), battery: val('battery') },
    { load: val('load'), export: val('export'), charge: val('charge') },
  );
  const sig = flows.map((f) => `${f.from}${f.to}${f.value.toFixed(0)}`).join();

  const option = useMemo(() => {
    const used = new Set<FlowSource | FlowSink>();
    for (const f of flows) {
      used.add(f.from);
      used.add(f.to);
    }
    return {
      animation: false,
      tooltip: {
        ...tooltipBase(),
        trigger: 'item',
        formatter: (p: unknown) => {
          const x = p as { dataType: string; name: string; value: number; data: { source?: string; target?: string } };
          const label = x.dataType === 'edge' ? `${x.data.source} → ${x.data.target}` : x.name;
          return `${escapeHtml(label)}: <b>${escapeHtml(formatValue(x.value, unit))}</b>`;
        },
      },
      series: [
        {
          type: 'sankey',
          left: 8,
          right: 110,
          top: 12,
          bottom: 12,
          nodeWidth: 12,
          nodeGap: 14,
          nodeAlign: 'justify',
          layoutIterations: 0,
          emphasis: { focus: 'adjacency' },
          label: {
            color: cssVar('--text'),
            fontSize: 12,
            formatter: (p: unknown) => {
              const x = p as { name: string; value: number };
              return `${x.name}\n{v|${formatValue(x.value, unit)}}`;
            },
            rich: { v: { color: cssVar('--muted'), fontSize: 11 } },
          },
          lineStyle: { color: 'gradient', opacity: 0.35, curveness: 0.5 },
          data: [...used].map((r) => ({ name: NODE[r].name, itemStyle: { color: cssVar(NODE[r].color), borderWidth: 0 } })),
          links: flows.map((f) => ({ source: NODE[f.from].name, target: NODE[f.to].name, value: f.value })),
        },
      ],
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sig, unit]);

  const mismatch = Object.entries(unallocated)
    .filter(([, v]) => (v ?? 0) > 50)
    .map(([k, v]) => `${NODE[k as FlowSource].name} ${formatValue(v, unit)}`);
  return (
    <div className="hs-widget">
      {mismatch.length > 0 && (
        <div className="hs-overlay">
          <span className="hs-badge" title="Source power that no measured sink accounts for (losses / measurement mismatch)">
            unaccounted: {mismatch.join(', ')}
          </span>
        </div>
      )}
      <div className="hs-widget-chart">
        <EChart option={option} />
      </div>
      <WidgetState loading={latest.loading} error={latest.data ? undefined : latest.error} empty={flows.length === 0} emptyText="No power flowing" />
    </div>
  );
}

export function SankeyEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <TextOpt {...p} k="pv" label="Solar tag" placeholder="pv_power" />
      <TextOpt {...p} k="grid" label="Grid import tag" placeholder="grid_import_power" />
      <TextOpt {...p} k="battery" label="Battery discharge tag" placeholder="battery_discharge_power" />
      <TextOpt {...p} k="load" label="Home load tag" placeholder="load_power" />
      <TextOpt {...p} k="export" label="Grid export tag" placeholder="grid_export_power" />
      <TextOpt {...p} k="charge" label="Battery charge tag" placeholder="battery_charge_power" />
    </Editor>
  );
}
