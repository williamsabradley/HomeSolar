// Trend explorer (unit 9): ECharts option for the trend chart (pure, no React).
import type { Series } from '../api/types';
import { axisStyle, escapeHtml, legendBase, tooltipBase } from '../widgets/lib/chart';
import { formatTime, formatValue } from '../widgets/lib/format';
import type { TimeWindow } from '../widgets/lib/series';
import { assignAxes, type TrendTag } from './TrendsApi';

export interface ChartInput {
  series: Series[];
  /** Previous-period series, already shifted onto the current time axis. */
  compare: Series[];
  compareLabel: string;
  tags: TrendTag[];
  colors: Record<string, string>;
  extent: TimeWindow;
  zoom: TimeWindow | null;
  bucketS: number;
  legendSelected: Record<string, boolean>;
  /** Narrow (phone) layout: tighter axis offsets, larger touch slider. */
  compact?: boolean;
}

/** True when a series has a non-degenerate min/max spread somewhere (aggregated buckets). */
export function hasSpread(s: Series): boolean {
  return s.points.some((p) => p[3] > p[2]);
}


export function trendOption(inp: ChartInput) {
  const AXIS_PX = inp.compact ? 44 : 56;
  const slider = inp.compact ? 28 : 18;
  const cfg = new Map(inp.tags.map((t) => [t.key, t]));
  const { axes, index } = assignAxes(
    inp.series.map((s) => ({ key: s.key, unit: s.unit, axis: cfg.get(s.key)?.axis ?? 'auto' })),
    AXIS_PX,
  );
  if (axes.length === 0) axes.push({ unit: '', side: 'left', offset: 0 });
  const units: Record<string, string> = {};
  const spread = new Map<string, Map<number, [number, number]>>();
  const out: Record<string, unknown>[] = [];

  inp.series.forEach((s, i) => {
    const t = cfg.get(s.key);
    const style = t?.style ?? 'line';
    const color = inp.colors[s.key];
    const yAxisIndex = index[s.key] ?? 0;
    units[s.key] = s.unit;
    const data = s.points.map((p) => [p[0], p[1]]);
    out.push({
      id: s.key,
      name: s.name,
      type: style === 'bar' ? 'bar' : 'line',
      yAxisIndex,
      showSymbol: false,
      symbolSize: 4,
      step: style === 'step' ? 'end' : false,
      areaStyle: style === 'area' ? { opacity: 0.22, color } : undefined,
      lineStyle: { width: 1.5, color },
      itemStyle: { color },
      barMaxWidth: 24,
      emphasis: { focus: 'series' },
      data,
      z: 3,
    });
    if (t?.show_minmax !== false && hasSpread(s)) {
      spread.set(s.key, new Map(s.points.map((p) => [p[0], [p[2], p[3]]])));
      const common = {
        type: 'line',
        yAxisIndex,
        showSymbol: false,
        silent: true,
        stack: `__band${i}`,
        stackStrategy: 'all',
        lineStyle: { opacity: 0 },
        step: style === 'step' ? 'end' : false,
        tooltip: { show: false },
        z: 1,
      };
      out.push({ ...common, id: `__lo:${s.key}`, name: s.name, data: s.points.map((p) => [p[0], p[2]]) });
      out.push({ ...common, id: `__hi:${s.key}`, name: s.name, areaStyle: { color, opacity: 0.16 }, data: s.points.map((p) => [p[0], p[3] - p[2]]) });
    }
  });

  for (const s of inp.compare) {
    const yAxisIndex = index[s.key];
    if (yAxisIndex === undefined) continue;
    const id = `cmp:${s.key}`;
    const color = inp.colors[s.key];
    units[id] = s.unit;
    out.push({
      id,
      name: `${s.name} (${inp.compareLabel})`,
      type: 'line',
      yAxisIndex,
      showSymbol: false,
      step: cfg.get(s.key)?.style === 'step' ? 'end' : false,
      lineStyle: { width: 1.2, type: 'dashed', color, opacity: 0.65 },
      itemStyle: { color },
      data: s.points.map((p) => [p[0], p[1]]),
      z: 2,
    });
  }

  const ax = axisStyle();
  const yAxis = axes.map((a, i) => ({
    type: 'value',
    position: a.side,
    offset: a.offset,
    scale: true,
    name: a.unit,
    nameLocation: 'end',
    nameGap: 8,
    ...ax,
    splitLine: { ...ax.splitLine, show: i === 0 },
    axisLine: { ...ax.axisLine, show: true },
    axisLabel: { ...ax.axisLabel, fontSize: inp.compact ? 10 : 12, formatter: (v: number) => formatValue(v, a.unit) },
  }));
  const left = axes.filter((a) => a.side === 'left').length;
  const right = axes.filter((a) => a.side === 'right').length;

  const { extent, zoom } = inp;
  const span = extent.to - extent.from || 1;
  const start = zoom ? Math.max(0, ((zoom.from - extent.from) / span) * 100) : 0;
  const end = zoom ? Math.min(100, ((zoom.to - extent.from) / span) * 100) : 100;

  const names = [...inp.series.map((s) => s.name), ...inp.compare.filter((s) => index[s.key] !== undefined).map((s) => `${s.name} (${inp.compareLabel})`)];

  return {
    animation: false,
    grid: { left: 8 + Math.max(0, left - 1) * AXIS_PX, right: 12 + Math.max(0, right - 1) * AXIS_PX, top: 44, bottom: slider + 38, containLabel: true },
    legend: { ...legendBase(), right: 0, data: names, selected: inp.legendSelected },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      axisPointer: { type: 'cross', label: { backgroundColor: '#333' } },
      formatter: trendTooltip(units, spread, () => inp.bucketS),
    },
    xAxis: { type: 'time', min: extent.from, max: extent.to, ...ax, splitLine: { show: false } },
    yAxis,
    dataZoom: [
      { type: 'inside', xAxisIndex: 0, start, end, filterMode: 'none', minValueSpan: 60_000, zoomOnMouseWheel: true, moveOnMouseMove: true, preventDefaultMouseMove: true },
      { type: 'slider', xAxisIndex: 0, start, end, height: slider, bottom: 6, handleSize: inp.compact ? '120%' : '100%', filterMode: 'none', showDetail: false, borderColor: 'transparent', minValueSpan: 60_000 },
    ],
    series: out,
  };
}

interface TipItem {
  seriesName?: string;
  seriesId?: string;
  marker?: string;
  value?: unknown;
  axisValue?: unknown;
}

/** Crosshair tooltip: every visible series at the pointer, with the bucket's min–max when known. */
export function trendTooltip(units: Record<string, string>, spread: Map<string, Map<number, [number, number]>>, bucketS: () => number) {
  return (raw: unknown): string => {
    const items = ((Array.isArray(raw) ? raw : [raw]) as TipItem[]).filter((p) => !String(p.seriesId ?? '').startsWith('__'));
    if (items.length === 0) return '';
    const ts = Number(items[0].axisValue ?? (Array.isArray(items[0].value) ? items[0].value[0] : 0));
    const lines = items.map((p) => {
      const id = p.seriesId ?? '';
      const val = Array.isArray(p.value) ? p.value : [ts, p.value];
      const unit = units[id] ?? '';
      let line = `${p.marker ?? ''}${escapeHtml(p.seriesName ?? '')}: <b>${escapeHtml(formatValue(Number(val[1]), unit))}</b>`;
      const mm = spread.get(id)?.get(Number(val[0]));
      if (mm) line += ` <span style="opacity:.7">(${escapeHtml(formatValue(mm[0], unit))} – ${escapeHtml(formatValue(mm[1], unit))})</span>`;
      return line;
    });
    return `${escapeHtml(formatTime(ts, bucketS()))}<br/>${lines.join('<br/>')}`;
  };
}
