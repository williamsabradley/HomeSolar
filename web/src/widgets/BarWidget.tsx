import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useSeries, useTagMeta } from './lib/data';
import { aggregateBuckets, autoBucket, pointsForBucket, type BucketSize, type BucketValue } from './lib/energy';
import { formatValue } from './lib/format';
import { optBool, optNum, optRecord, optStr, parseThresholds } from './lib/options';
import { seriesColors } from './lib/palette';
import { isLive, rangeToMs, resolveRange } from './lib/range';
import { axisStyle, escapeHtml, legendBase, tooltipBase } from './lib/chart';
import { CheckOpt, ColorsOpt, Editor, NumberOpt, RangeOpt, SelectOpt, ThresholdsOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

function bucketLabel(ms: number, size: BucketSize): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  switch (size) {
    case 'hour':
      return `${pad(d.getDate())}/${pad(d.getMonth() + 1)} ${pad(d.getHours())}:00`;
    case 'day':
      return `${d.toLocaleDateString(undefined, { weekday: 'short' })} ${pad(d.getDate())}/${pad(d.getMonth() + 1)}`;
    case 'week':
      return `wk ${pad(d.getDate())}/${pad(d.getMonth() + 1)}`;
    case 'month':
      return d.toLocaleDateString(undefined, { month: 'short', year: 'numeric' });
  }
}

/**
 * Time-bucketed bars. Counter/daily tags show the energy per bucket (delta), other tags the average;
 * see lib/energy.ts for the exact rules.
 */
export default function BarWidget({ def, range }: WidgetProps) {
  const o = def.options;
  const eff = resolveRange(range, o.range);
  const meta = useTagMeta(def.tags);
  const { from, to } = rangeToMs(eff);
  const choice = optStr(o, 'bucket', 'auto');
  const size: BucketSize = choice === 'auto' ? autoBucket(to - from) : (choice as BucketSize);
  const points = pointsForBucket(to - from, size);
  const res = useSeries(def.tags, eff, points, { refreshMs: isLive(eff) ? 5 * 60_000 : undefined });

  const option = useMemo(() => {
    const series = res.data?.series ?? [];
    const colors = seriesColors(series.map((s) => s.key), optRecord(o, 'colors'));
    const per: { key: string; name: string; unit: string; values: BucketValue[] }[] = series.map((s) => ({
      key: s.key,
      name: s.name,
      unit: s.unit,
      values: aggregateBuckets(s.points, meta?.get(s.key)?.kind, size),
    }));
    const starts = [...new Set(per.flatMap((s) => s.values.map((v) => v.start)))].sort((a, b) => a - b);
    const idx = new Map(starts.map((s, i) => [s, i]));
    const stacked = optBool(o, 'stacked');
    const thresholds = parseThresholds(o.thresholds);
    const unit = per[0]?.unit ?? '';
    const units = new Map(per.map((s) => [s.name, s.unit]));
    const ax = axisStyle();
    const decimals = optNum(o, 'decimals');
    return {
      animation: false,
      grid: { left: 8, right: 12, top: 30, bottom: 8, containLabel: true },
      legend: { ...legendBase(), data: per.map((s) => s.name) },
      tooltip: {
        ...tooltipBase(),
        trigger: 'axis',
        axisPointer: { type: 'shadow' },
        formatter: (raw: unknown) => {
          const items = (Array.isArray(raw) ? raw : [raw]) as { seriesName: string; marker: string; value: number | null; axisValueLabel: string }[];
          if (!items.length) return '';
          return [
            escapeHtml(items[0].axisValueLabel),
            ...items.filter((p) => p.value !== null).map((p) => `${p.marker}${escapeHtml(p.seriesName)}: <b>${escapeHtml(formatValue(p.value, units.get(p.seriesName) ?? '', decimals))}</b>`),
          ].join('<br/>');
        },
      },
      xAxis: { type: 'category', data: starts.map((s) => bucketLabel(s, size)), ...ax, splitLine: { show: false } },
      yAxis: { type: 'value', min: optNum(o, 'y_min'), max: optNum(o, 'y_max'), ...ax, axisLabel: { ...ax.axisLabel, formatter: (v: number) => formatValue(v, unit) } },
      series: per.map((s, i) => {
        const data: (number | null)[] = starts.map(() => null);
        for (const v of s.values) data[idx.get(v.start) as number] = v.value;
        return {
          id: s.key,
          name: s.name,
          type: 'bar',
          stack: stacked ? 'total' : undefined,
          itemStyle: { color: colors[s.key], borderRadius: stacked ? 0 : [3, 3, 0, 0] },
          barMaxWidth: 48,
          data,
          markLine:
            i === 0 && thresholds.length
              ? { symbol: 'none', silent: true, data: thresholds.map((t) => ({ yAxis: t.value, lineStyle: { color: t.color, type: 'dashed' }, label: { color: t.color } })) }
              : undefined,
        };
      }),
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [res.data, meta, size, JSON.stringify(o)]);

  if (def.tags.length === 0) return <NeedTags />;
  const empty = !res.data || res.data.series.every((s) => s.points.length === 0);
  return (
    <div className="hs-widget">
      <div className="hs-overlay">
        <span className="hs-badge" title="Bucket size">
          per {size}
        </span>
      </div>
      <div className="hs-widget-chart">
        <EChart option={option} />
      </div>
      <WidgetState loading={res.loading || !meta} error={res.error} empty={empty} />
    </div>
  );
}

export function BarEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <SelectOpt
        {...p}
        k="bucket"
        label="Bucket"
        dflt="auto"
        choices={[['auto', 'Auto'], ['hour', 'Hour'], ['day', 'Day'], ['week', 'Week'], ['month', 'Month']]}
      />
      <RangeOpt {...p} />
      <CheckOpt {...p} k="stacked" label="Stacked (else grouped)" />
      <NumberOpt {...p} k="y_min" label="Y min" />
      <NumberOpt {...p} k="y_max" label="Y max" />
      <NumberOpt {...p} k="decimals" label="Decimals" min={0} max={6} step={1} />
      <ThresholdsOpt {...p} />
      <ColorsOpt {...p} />
    </Editor>
  );
}
