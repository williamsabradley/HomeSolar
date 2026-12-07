import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useLatest, useSeries, useTagMeta } from './lib/data';
import { energyOverRange } from './lib/energy';
import { formatKWh, formatValue } from './lib/format';
import { optBool, optRecord, optStr } from './lib/options';
import { cssVar, seriesColors } from './lib/palette';
import { isLive, resolveRange } from './lib/range';
import { escapeHtml, legendBase, tooltipBase } from './lib/chart';
import { CheckOpt, ColorsOpt, Editor, RangeOpt, SelectOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

interface Slice {
  key: string;
  name: string;
  value: number;
  label: string;
}

/** Share of several tags: latest values, or energy (kWh) over the range. */
export default function PieWidget({ def, range }: WidgetProps) {
  const o = def.options;
  const mode = optStr(o, 'mode', 'latest');
  const donut = optBool(o, 'donut', true);
  const eff = resolveRange(range, o.range);
  const latest = useLatest();
  const meta = useTagMeta(def.tags);
  const res = useSeries(def.tags, eff, 1000, { enabled: mode === 'energy', refreshMs: isLive(eff) ? 5 * 60_000 : undefined });

  const slices: Slice[] = useMemo(() => {
    if (mode === 'energy') {
      return (res.data?.series ?? []).map((s) => {
        const v = energyOverRange(s.points, meta?.get(s.key)?.kind, s.unit, res.data?.bucket_s ?? 0) ?? 0;
        return { key: s.key, name: s.name, value: v, label: formatKWh(v) };
      });
    }
    return def.tags.flatMap((k) => {
      const r = latest.data?.get(k);
      return r ? [{ key: k, name: r.name, value: r.value, label: formatValue(r.value, r.unit) }] : [];
    });
  }, [mode, res.data, meta, latest.data, def.tags]);

  const option = useMemo(() => {
    const colors = seriesColors(slices.map((s) => s.key), optRecord(o, 'colors'));
    const labels = new Map(slices.map((s) => [s.name, s.label]));
    return {
      animation: false,
      legend: { ...legendBase(), right: 0 },
      tooltip: {
        ...tooltipBase(),
        trigger: 'item',
        formatter: (p: unknown) => {
          const x = p as { name: string; percent: number; marker: string };
          return `${x.marker}${escapeHtml(x.name)}: <b>${escapeHtml(labels.get(x.name) ?? '')}</b> (${x.percent.toFixed(1)}%)`;
        },
      },
      series: [
        {
          type: 'pie',
          radius: donut ? ['45%', '72%'] : [0, '72%'],
          center: ['50%', '56%'],
          itemStyle: { borderColor: cssVar('--panel'), borderWidth: 2 },
          label: { color: cssVar('--text'), formatter: '{d}%', fontSize: 11 },
          labelLine: { lineStyle: { color: cssVar('--border') } },
          data: slices.map((s) => ({ name: s.name, value: Math.max(0, s.value), itemStyle: { color: colors[s.key] } })),
        },
      ],
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [slices, donut, JSON.stringify(o)]);

  if (def.tags.length === 0) return <NeedTags n={2} />;
  const loading = mode === 'energy' ? res.loading || !meta : latest.loading;
  const error = mode === 'energy' ? res.error : latest.data ? undefined : latest.error;
  const empty = slices.length === 0 || slices.every((s) => s.value <= 0);
  return (
    <div className="hs-widget">
      <div className="hs-widget-chart">
        <EChart option={option} />
      </div>
      <WidgetState loading={loading} error={error} empty={empty} emptyText={mode === 'energy' ? 'No energy in range' : 'All values are zero'} />
    </div>
  );
}

export function PieEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <SelectOpt {...p} k="mode" label="Values" dflt="latest" choices={[['latest', 'Latest values'], ['energy', 'Energy over range (kWh)']]} />
      <RangeOpt {...p} />
      <CheckOpt {...p} k="donut" label="Donut" dflt />
      <ColorsOpt {...p} />
    </Editor>
  );
}
