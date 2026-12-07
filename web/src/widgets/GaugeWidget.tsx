import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useLatest } from './lib/data';
import { formatAge, scaleFor, scaleValue } from './lib/format';
import { optNum, optRecord, optStr, parseThresholds, type Threshold } from './lib/options';
import { colorForKey, cssVar } from './lib/palette';
import { Editor, NumberOpt, TextOpt, ThresholdsOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

/** ECharts gauge axisLine color stops: base color up to the first threshold, then each threshold's color. */
export function gaugeBands(min: number, max: number, thresholds: Threshold[], base: string): [number, string][] {
  const span = max - min || 1;
  const out: [number, string][] = [];
  let color = base;
  for (const t of thresholds) {
    const f = (t.value - min) / span;
    if (f <= 0) {
      color = t.color;
      continue;
    }
    if (f >= 1) break;
    out.push([f, color]);
    color = t.color;
  }
  out.push([1, color]);
  return out;
}

/** Single latest value on a dial (refreshes every 5 s). */
export default function GaugeWidget({ def }: WidgetProps) {
  const o = def.options;
  const key = def.tags[0];
  const latest = useLatest();
  const row = key ? latest.data?.get(key) : undefined;
  const unit = optStr(o, 'unit', row?.unit ?? '');
  const min = optNum(o, 'min', 0);
  const max = optNum(o, 'max', unit === '%' ? 100 : unit === 'W' ? 10000 : 100);
  const decimals = optNum(o, 'decimals');

  const option = useMemo(() => {
    const base = optRecord(o, 'colors')[key ?? ''] || (key ? colorForKey(key) : cssVar('--solar'));
    const thresholds = parseThresholds(o.thresholds);
    const value = row?.value;
    // Scale the dial by the max so a 0..10000 W gauge reads in kW.
    const factor = scaleFor(max, unit).factor;
    const fmt = (v: number) => String(Number(v.toPrecision(4)));
    return {
      animation: true,
      series: [
        {
          type: 'gauge',
          min: min / factor,
          max: max / factor,
          radius: '95%',
          center: ['50%', '58%'],
          startAngle: 210,
          endAngle: -30,
          progress: { show: true, width: 10, itemStyle: { color: base } },
          axisLine: { lineStyle: { width: 10, color: gaugeBands(min, max, thresholds, cssVar('--panel-2')) } },
          pointer: { show: true, length: '55%', width: 4, itemStyle: { color: cssVar('--text') } },
          axisTick: { show: false },
          splitLine: { length: 8, distance: 2, lineStyle: { color: cssVar('--border'), width: 1 } },
          axisLabel: { color: cssVar('--muted'), distance: 14, fontSize: 10, formatter: (v: number) => fmt(v) },
          anchor: { show: false },
          title: { show: false },
          detail: {
            valueAnimation: false,
            offsetCenter: [0, '38%'],
            fontSize: 22,
            fontWeight: 700,
            color: cssVar('--text'),
            formatter: () => {
              const s = scaleValue(value, unit, decimals);
              return s.unit ? `${s.text} {u|${s.unit}}` : s.text;
            },
            rich: { u: { fontSize: 13, color: cssVar('--muted'), padding: [0, 0, 0, 3] } },
          },
          data: [{ value: value === undefined ? 0 : Math.min(max, Math.max(min, value)) / factor }],
        },
      ],
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [row?.value, key, unit, min, max, decimals, JSON.stringify(o)]);

  if (!key) return <NeedTags />;
  return (
    <div className="hs-widget">
      {row && (
        <div className="hs-overlay">
          <span className="hs-badge" title={`Last sample ${row.ts}`}>
            {formatAge(row.ts)} ago
          </span>
        </div>
      )}
      <div className="hs-widget-chart">
        <EChart option={option} />
      </div>
      <WidgetState loading={latest.loading} error={latest.data ? undefined : latest.error} empty={!row} emptyText={`No value for ${key}`} />
    </div>
  );
}

export function GaugeEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <NumberOpt {...p} k="min" label="Min" placeholder="0" />
      <NumberOpt {...p} k="max" label="Max" placeholder="100" />
      <NumberOpt {...p} k="decimals" label="Decimals" min={0} max={6} step={1} />
      <TextOpt {...p} k="unit" label="Unit override" placeholder="tag unit" />
      <ThresholdsOpt {...p} label="Bands (value:color, …)" />
    </Editor>
  );
}
