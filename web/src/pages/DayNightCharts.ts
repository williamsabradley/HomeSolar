// ECharts option builders for the Day vs night page (pure functions of the API data).
import type { DnHeatmap, DnProfile, DnReport, DnRow } from './DayNightApi';
import { movingAverage, nightRuns } from './DayNightApi';
import { axisStyle, escapeHtml, legendBase, tooltipBase } from '../widgets/lib/chart';
import { formatKWh, formatValue } from '../widgets/lib/format';
import { cssVar } from '../widgets/lib/palette';

export interface DnColors {
  solar: string;
  gridDay: string;
  gridNight: string;
  load: string;
  export: string;
  muted: string;
  panel: string;
}

export function dnColors(): DnColors {
  const grid = cssVar('--grid');
  return {
    solar: cssVar('--solar'),
    gridDay: withAlpha(grid, 0.55),
    gridNight: grid,
    load: cssVar('--load'),
    export: cssVar('--battery'),
    muted: cssVar('--muted'),
    panel: cssVar('--panel-2'),
  };
}

/** `#rrggbb` + alpha → `rgba()`; other colour strings are returned unchanged. */
export function withAlpha(hex: string, a: number): string {
  const m = /^#([0-9a-f]{6})$/i.exec(hex.trim());
  if (!m) return hex;
  const n = parseInt(m[1], 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}

interface TipItem {
  marker?: string;
  seriesName?: string;
  value?: unknown;
  axisValue?: unknown;
  name?: string;
}

function itemsOf(raw: unknown): TipItem[] {
  return (Array.isArray(raw) ? raw : [raw]) as TipItem[];
}

function tipLines(items: TipItem[], fmt: (v: number) => string): string {
  return items
    .filter((p) => p.value !== null && p.value !== undefined && p.value !== '-')
    .map((p) => `${p.marker ?? ''}${escapeHtml(p.seriesName ?? '')}: <b>${escapeHtml(fmt(Number(p.value)))}</b>`)
    .join('<br/>');
}

/** Stacked bars per period (solar→home, grid by day, grid at night) with an export line. */
export function periodBarsOption(rep: DnReport, c: DnColors) {
  const ax = axisStyle();
  const labels = rep.rows.map((r) => r.label);
  const bar = (name: string, color: string, get: (r: DnRow) => number) => ({
    name,
    type: 'bar',
    stack: 'load',
    barMaxWidth: 36,
    itemStyle: { color },
    emphasis: { focus: 'series' },
    data: rep.rows.map(get),
  });
  return {
    animation: false,
    grid: { top: 34, left: 52, right: 16, bottom: 28 },
    legend: { ...legendBase(), right: 0 },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      axisPointer: { type: 'shadow' },
      formatter: (raw: unknown) => {
        const items = itemsOf(raw);
        const row = rep.rows.find((r) => r.label === String(items[0]?.axisValue ?? ''));
        const head = escapeHtml(String(items[0]?.axisValue ?? ''));
        const total = row ? `<br/>House total: <b>${escapeHtml(formatKWh(row.total_load))}</b>` : '';
        return `${head}<br/>${tipLines(items, (v) => formatKWh(v))}${total}`;
      },
    },
    xAxis: { type: 'category', data: labels, ...ax },
    yAxis: { type: 'value', name: 'kWh', ...ax },
    series: [
      bar('Solar → home', c.solar, (r) => r.solar_to_home),
      bar('Grid by day', c.gridDay, (r) => r.day_shortfall),
      bar('Grid at night', c.gridNight, (r) => r.night_shortfall),
      {
        name: 'Exported',
        type: 'line',
        symbolSize: 5,
        lineStyle: { type: 'dashed', width: 2 },
        itemStyle: { color: c.export },
        data: rep.rows.map((r) => r.export),
      },
    ],
  };
}

/** Donut of where the house's energy came from over the whole range. */
export function sourcesDonutOption(rep: DnReport, c: DnColors) {
  const t = rep.totals;
  return {
    animation: false,
    tooltip: {
      ...tooltipBase(),
      trigger: 'item',
      formatter: (p: unknown) => {
        const it = p as { name: string; value: number; percent: number };
        return `${escapeHtml(it.name)}: <b>${escapeHtml(formatKWh(it.value))}</b> (${it.percent.toFixed(1)}%)`;
      },
    },
    legend: { ...legendBase(), right: 0, top: 'bottom' },
    series: [
      {
        type: 'pie',
        radius: ['45%', '72%'],
        center: ['50%', '45%'],
        avoidLabelOverlap: true,
        label: { color: c.muted, formatter: '{d}%' },
        data: [
          { name: 'Solar → home', value: t.solar_to_home, itemStyle: { color: c.solar } },
          { name: 'Grid by day', value: t.day_shortfall, itemStyle: { color: c.gridDay } },
          { name: 'Grid at night', value: t.night_shortfall, itemStyle: { color: c.gridNight } },
        ].filter((d) => d.value > 0),
      },
    ],
  };
}

/** Average 24-h profile: stacked solar→home + grid import areas, house load line, export line,
 * with night stretches shaded. */
export function profileOption(p: DnProfile, c: DnColors) {
  const ax = axisStyle();
  const labels = p.slots.map((s) => s.label);
  const end = (i: number) => (i + 1 < labels.length ? labels[i + 1] : '24:00');
  const shade = nightRuns(p.slots).map(([a, b]) => [{ xAxis: labels[a] }, { xAxis: b + 1 < labels.length ? labels[b + 1] : labels[b] }]);
  const area = (name: string, color: string, data: (number | null)[], extra: object = {}) => ({
    name,
    type: 'line',
    stack: 'supply',
    symbol: 'none',
    smooth: true,
    lineStyle: { width: 0 },
    areaStyle: { color, opacity: 0.85 },
    itemStyle: { color },
    data,
    ...extra,
  });
  return {
    animation: false,
    grid: { top: 34, left: 56, right: 16, bottom: 28 },
    legend: { ...legendBase(), right: 0 },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      formatter: (raw: unknown) => {
        const items = itemsOf(raw);
        const i = labels.indexOf(String(items[0]?.axisValue ?? ''));
        const s = p.slots[i];
        const frac = s && s.day_fraction !== null ? `<br/><span style="opacity:.7">daylight ${(s.day_fraction * 100).toFixed(0)}% of the time</span>` : '';
        return `${escapeHtml(labels[i] ?? '')}–${escapeHtml(i >= 0 ? end(i) : '')}<br/>${tipLines(items, (v) => formatValue(v, 'W'))}${frac}`;
      },
    },
    xAxis: { type: 'category', boundaryGap: false, data: labels, ...ax },
    yAxis: { type: 'value', name: 'W', ...ax, axisLabel: { ...ax.axisLabel, formatter: (v: number) => formatValue(v, 'W') } },
    series: [
      area(
        'Solar → home',
        c.solar,
        p.slots.map((s) => s.solar_w),
        { markArea: { silent: true, itemStyle: { color: 'rgba(0,0,0,0.28)' }, data: shade } },
      ),
      area('Grid import', c.gridNight, p.slots.map((s) => s.import_w)),
      { name: 'House load', type: 'line', symbol: 'none', smooth: true, lineStyle: { width: 2 }, itemStyle: { color: c.load }, data: p.slots.map((s) => s.load_w) },
      {
        name: 'Exported',
        type: 'line',
        symbol: 'none',
        smooth: true,
        lineStyle: { width: 1.5, type: 'dashed' },
        itemStyle: { color: c.export },
        data: p.slots.map((s) => s.export_w),
      },
    ],
  };
}

/** Hour × date heatmap of average house load (or grid import). */
export function heatmapOption(h: DnHeatmap, metric: 'load' | 'import', c: DnColors) {
  const ax = axisStyle();
  const idx = metric === 'load' ? 2 : 3;
  const data = h.cells.map((cell) => [cell[1], cell[0], cell[idx]]);
  const values = data.map((d) => d[2]);
  const max = values.length ? Math.max(...values) : 1;
  const color = metric === 'load' ? c.load : c.gridNight;
  const hours = Array.from({ length: 24 }, (_, i) => `${String(i).padStart(2, '0')}`);
  return {
    animation: false,
    grid: { top: 8, left: 84, right: 16, bottom: 56 },
    tooltip: {
      ...tooltipBase(),
      formatter: (p: unknown) => {
        const v = (p as { value: number[] }).value;
        const date = h.dates[v[1]] ?? '';
        return `${escapeHtml(date)} ${hours[v[0]]}:00–${String(v[0] + 1).padStart(2, '0')}:00<br/>${metric === 'load' ? 'House load' : 'Grid import'}: <b>${escapeHtml(formatValue(v[2], 'W'))}</b>`;
      },
    },
    xAxis: { type: 'category', data: hours, ...ax, splitArea: { show: false } },
    yAxis: { type: 'category', data: h.dates, ...ax, splitArea: { show: false } },
    visualMap: {
      min: 0,
      max: max > 0 ? max : 1,
      calculable: true,
      orient: 'horizontal',
      left: 'center',
      bottom: 0,
      itemHeight: 160,
      itemWidth: 10,
      textStyle: { color: c.muted },
      inRange: { color: [c.panel, color] },
      formatter: (v: number) => formatValue(v, 'W'),
    },
    series: [{ type: 'heatmap', data, progressive: 0 }],
  };
}

/** Night consumption per day (kWh) with a 7-day trailing moving average, plus avg night W. */
export function nightTrendOption(rows: DnRow[], c: DnColors) {
  const ax = axisStyle();
  const labels = rows.map((r) => r.label);
  const nightKwh = rows.map((r) => (r.night_hours > 0 ? r.night_load : null));
  const ma = movingAverage(
    rows.map((r, i) => ({ start: r.start, value: nightKwh[i] })),
    7,
  ).map((v) => (v === null ? null : Math.round(v * 1000) / 1000));
  return {
    animation: false,
    grid: { top: 34, left: 52, right: 56, bottom: 28 },
    legend: { ...legendBase(), right: 0 },
    tooltip: {
      ...tooltipBase(),
      trigger: 'axis',
      formatter: (raw: unknown) => {
        const items = itemsOf(raw);
        const head = escapeHtml(String(items[0]?.axisValue ?? ''));
        const lines = items
          .filter((p) => p.value !== null && p.value !== undefined)
          .map((p) => {
            const v = Number(p.value);
            const txt = p.seriesName === 'Avg night power' ? formatValue(v, 'W') : formatKWh(v);
            return `${p.marker ?? ''}${escapeHtml(p.seriesName ?? '')}: <b>${escapeHtml(txt)}</b>`;
          });
        return `${head}<br/>${lines.join('<br/>')}`;
      },
    },
    xAxis: { type: 'category', data: labels, ...ax },
    yAxis: [
      { type: 'value', name: 'kWh', ...ax },
      { type: 'value', name: 'W', ...ax, splitLine: { show: false } },
    ],
    series: [
      { name: 'Night consumption', type: 'bar', barMaxWidth: 28, itemStyle: { color: withAlpha(c.gridNight, 0.75) }, data: nightKwh },
      { name: '7-day average', type: 'line', symbol: 'none', smooth: true, lineStyle: { width: 2 }, itemStyle: { color: c.load }, data: ma, connectNulls: true },
      {
        name: 'Avg night power',
        type: 'line',
        yAxisIndex: 1,
        symbolSize: 4,
        lineStyle: { width: 1, type: 'dotted' },
        itemStyle: { color: c.muted },
        data: rows.map((r) => r.avg_night_w),
      },
    ],
  };
}
