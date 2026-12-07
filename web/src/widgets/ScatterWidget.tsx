import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useSeries } from './lib/data';
import { formatTime, formatValue } from './lib/format';
import { optNum, optRecord } from './lib/options';
import { colorForKey } from './lib/palette';
import { isLive, resolveRange } from './lib/range';
import { joinSeries } from './lib/series';
import { axisStyle, escapeHtml, tooltipBase } from './lib/chart';
import { Editor, NumberOpt, RangeOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

/** X vs Y of two tags over the range, joined on bucket timestamp. */
export default function ScatterWidget({ def, range }: WidgetProps) {
  const o = def.options;
  const eff = resolveRange(range, o.range);
  const tags = def.tags.slice(0, 2);
  const points = optNum(o, 'points', 500);
  const res = useSeries(tags.length === 2 ? tags : [], eff, points, { refreshMs: isLive(eff) ? 5 * 60_000 : undefined });

  const data = useMemo(() => {
    const ss = res.data?.series ?? [];
    const x = ss.find((s) => s.key === tags[0]);
    const y = ss.find((s) => s.key === tags[1]);
    return x && y ? { x, y, pts: joinSeries(x.points, y.points) } : undefined;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [res.data, tags.join()]);

  const option = useMemo(() => {
    if (!data) return {};
    const ax = axisStyle();
    const bucket = res.data?.bucket_s ?? 0;
    const color = optRecord(o, 'colors')[data.y.key] || colorForKey(data.y.key);
    return {
      animation: false,
      grid: { left: 8, right: 16, top: 16, bottom: 24, containLabel: true },
      tooltip: {
        ...tooltipBase(),
        trigger: 'item',
        formatter: (p: unknown) => {
          const v = (p as { value: [number, number, number] }).value;
          return `${escapeHtml(formatTime(v[2], bucket))}<br/>${escapeHtml(data.x.name)}: <b>${escapeHtml(formatValue(v[0], data.x.unit))}</b><br/>${escapeHtml(data.y.name)}: <b>${escapeHtml(formatValue(v[1], data.y.unit))}</b>`;
        },
      },
      xAxis: {
        type: 'value',
        scale: true,
        name: data.x.name,
        nameLocation: 'middle',
        nameGap: 22,
        ...ax,
        axisLabel: { ...ax.axisLabel, formatter: (v: number) => formatValue(v, data.x.unit) },
      },
      yAxis: {
        type: 'value',
        scale: true,
        name: data.y.name,
        ...ax,
        axisLabel: { ...ax.axisLabel, formatter: (v: number) => formatValue(v, data.y.unit) },
      },
      series: [{ type: 'scatter', symbolSize: 4, itemStyle: { color, opacity: 0.6 }, large: data.pts.length > 2000, data: data.pts }],
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data, JSON.stringify(o)]);

  if (tags.length < 2) return <NeedTags n={2} />;
  return (
    <div className="hs-widget">
      <div className="hs-widget-chart">
        <EChart option={option} />
      </div>
      <WidgetState loading={res.loading} error={res.error} empty={!data || data.pts.length === 0} />
    </div>
  );
}

export function ScatterEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <RangeOpt {...p} />
      <NumberOpt {...p} k="points" label="Points" placeholder="500" min={10} max={20000} step={10} />
    </Editor>
  );
}
