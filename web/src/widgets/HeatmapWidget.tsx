import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useSeries, useTagMeta } from './lib/data';
import { aggregateBuckets, bucketStart, nextBucket, pointsForBucket } from './lib/energy';
import { formatValue } from './lib/format';
import { optNum, optRecord, optStr } from './lib/options';
import { colorForKey, cssVar } from './lib/palette';
import { isLive, rangeToMs, resolveRange } from './lib/range';
import { axisStyle, escapeHtml, tooltipBase } from './lib/chart';
import { Editor, NumberOpt, RangeOpt, SelectOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

const pad = (n: number) => String(n).padStart(2, '0');
const dayKey = (ms: number) => {
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
};

/** Hour-of-day × day grid (or calendar of daily values) for one tag over the range. */
export default function HeatmapWidget({ def, range }: WidgetProps) {
  const o = def.options;
  const key = def.tags[0];
  const layout = optStr(o, 'layout', 'hourday');
  const eff = resolveRange(range, o.range);
  const meta = useTagMeta(def.tags);
  const { from, to } = rangeToMs(eff);
  const size = layout === 'calendar' ? 'day' : 'hour';
  const res = useSeries(key ? [key] : [], eff, pointsForBucket(to - from, size), { refreshMs: isLive(eff) ? 10 * 60_000 : undefined });

  const s = res.data?.series[0];
  const option = useMemo(() => {
    if (!s || !res.data) return {};
    const from = res.data.from;
    const to = res.data.to;
    const kind = meta?.get(s.key)?.kind;
    const cells = aggregateBuckets(s.points, kind, size);
    const values = cells.map((c) => c.value);
    const lo = optNum(o, 'min', values.length ? Math.min(...values) : 0);
    const hi = optNum(o, 'max', values.length ? Math.max(...values) : 1);
    const unit = s.unit;
    const color = optRecord(o, 'colors')[s.key] || colorForKey(s.key);
    const ax = axisStyle();
    const visualMap = {
      min: lo,
      max: hi === lo ? lo + 1 : hi,
      calculable: true,
      orient: 'horizontal',
      left: 'center',
      bottom: 0,
      itemHeight: 120,
      itemWidth: 10,
      textStyle: { color: cssVar('--muted') },
      inRange: { color: [cssVar('--panel-2'), color] },
      formatter: (v: number) => formatValue(v, unit),
    };
    const tooltip = {
      ...tooltipBase(),
      formatter: (p: unknown) => {
        const v = (p as { value: (string | number)[] }).value;
        // calendar points are [day, value]; hour×day points are [hour, day, value]
        const label = layout === 'calendar' ? String(v[0]) : `${v[1]} ${pad(Number(v[0]))}:00`;
        const value = Number(layout === 'calendar' ? v[1] : v[2]);
        return `${escapeHtml(label)}: <b>${escapeHtml(formatValue(value, unit))}</b>`;
      },
    };
    if (layout === 'calendar') {
      const first = cells.length ? cells[0].start : from;
      const last = cells.length ? cells[cells.length - 1].start : to;
      return {
        animation: false,
        tooltip,
        visualMap,
        calendar: {
          top: 28,
          left: 36,
          right: 12,
          bottom: 40,
          cellSize: ['auto', 'auto'],
          range: [dayKey(first), dayKey(last)],
          itemStyle: { color: 'transparent', borderColor: cssVar('--border') },
          splitLine: { lineStyle: { color: cssVar('--border') } },
          dayLabel: { color: cssVar('--muted'), firstDay: 1, nameMap: 'en' },
          monthLabel: { color: cssVar('--muted') },
          yearLabel: { show: false },
        },
        series: [{ type: 'heatmap', coordinateSystem: 'calendar', data: cells.map((c) => [dayKey(c.start), c.value]) }],
      };
    }
    const days: string[] = [];
    for (let d = bucketStart(from, 'day'); d <= to; d = nextBucket(d, 'day')) days.push(dayKey(d));
    const hoursAxis = Array.from({ length: 24 }, (_, h) => String(h));
    return {
      animation: false,
      tooltip,
      visualMap,
      grid: { left: 8, right: 12, top: 8, bottom: 44, containLabel: true },
      xAxis: { type: 'category', data: hoursAxis, ...ax, splitArea: { show: false }, splitLine: { show: false } },
      yAxis: { type: 'category', data: days, ...ax, splitLine: { show: false }, axisLabel: { ...ax.axisLabel, formatter: (d: string) => d.slice(5) } },
      series: [
        {
          type: 'heatmap',
          data: cells.map((c) => [String(new Date(c.start).getHours()), dayKey(c.start), c.value]),
          itemStyle: { borderColor: cssVar('--panel'), borderWidth: 1 },
        },
      ],
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [s, res.data, meta, layout, size, JSON.stringify(o)]);

  if (!key) return <NeedTags />;
  return (
    <div className="hs-widget">
      <div className="hs-widget-chart">
        <EChart option={option} />
      </div>
      <WidgetState loading={res.loading || !meta} error={res.error} empty={!s || s.points.length === 0} />
    </div>
  );
}

export function HeatmapEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <SelectOpt {...p} k="layout" label="Layout" dflt="hourday" choices={[['hourday', 'Hour of day × day'], ['calendar', 'Calendar (daily)']]} />
      <RangeOpt {...p} />
      <NumberOpt {...p} k="min" label="Color min" />
      <NumberOpt {...p} k="max" label="Color max" />
    </Editor>
  );
}
