import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type * as echarts from 'echarts';
import EChart from '../components/EChart';
import type { SeriesResponse } from '../api/types';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useElementWidth, useSeries } from './lib/data';
import { mergeDetail, type TimeWindow } from './lib/series';
import { formatBucket, formatValue } from './lib/format';
import { optBool, optNum, optRecord, optStr, parseThresholds } from './lib/options';
import { seriesColors } from './lib/palette';
import { clampPoints, isLive, resolveRange } from './lib/range';
import { axisStyle, legendBase, timeTooltip, tooltipBase } from './lib/chart';
import { CheckOpt, ColorsOpt, Editor, NumberOpt, RangeOpt, SelectOpt, ThresholdsOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

type Style = 'line' | 'area' | 'step';

/** Multi-series time chart with zoom-driven resolution (refetches the visible window on zoom). */
export default function LineWidget({ def, range, width }: WidgetProps) {
  const o = def.options;
  const eff = resolveRange(range, o.range);
  const [boxRef, measured] = useElementWidth<HTMLDivElement>();
  const px = width ?? measured;
  const points = clampPoints(px ?? 800);
  const overview = useSeries(def.tags, eff, points, {
    enabled: px !== undefined,
    refreshMs: isLive(eff) ? optNum(o, 'refresh_s', 60) * 1000 : undefined,
  });

  // Zoom window in absolute ms; `zoomRef` updates immediately, `zoom` (debounced) drives the refetch.
  const [zoom, setZoom] = useState<TimeWindow | null>(null);
  const zoomRef = useRef<TimeWindow | null>(null);
  const extentRef = useRef<TimeWindow | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>();
  const chartRef = useRef<echarts.ECharts | null>(null);

  const extent: TimeWindow | null = overview.data ? { from: overview.data.from, to: overview.data.to } : null;
  extentRef.current = extent;

  // Forget the zoom when the range or the tags change.
  const rangeKey = `${eff.from}|${eff.to}|${def.tags.join()}`;
  useEffect(() => {
    zoomRef.current = null;
    setZoom(null);
  }, [rangeKey]);
  useEffect(() => () => clearTimeout(timer.current), []);

  const detail = useSeries(def.tags, zoom ?? eff, points, { enabled: zoom !== null });

  const onInit = useCallback((c: echarts.ECharts) => {
    chartRef.current = c;
    c.on('datazoom', () => {
      const ext = extentRef.current;
      if (!ext) return;
      const dz = (c.getOption() as { dataZoom?: { start?: number; end?: number }[] }).dataZoom?.[0];
      const start = dz?.start ?? 0;
      const end = dz?.end ?? 100;
      const span = ext.to - ext.from;
      const win = start <= 0.01 && end >= 99.99 ? null : { from: Math.round(ext.from + (span * start) / 100), to: Math.round(ext.from + (span * end) / 100) };
      zoomRef.current = win;
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setZoom(win), 300);
    });
  }, []);

  const resetZoom = () => {
    clearTimeout(timer.current);
    zoomRef.current = null;
    setZoom(null);
  };

  const shown: SeriesResponse | undefined = zoom && detail.data ? detail.data : overview.data;
  const series = useMemo(
    () => mergeDetail(overview.data?.series ?? [], zoom ? detail.data?.series : undefined, zoom),
    [overview.data, detail.data, zoom],
  );

  const option = useMemo(() => {
    if (!extent) return {};
    const style = optStr<Style>(o, 'style', 'line');
    const stacked = optBool(o, 'stacked');
    const smooth = optBool(o, 'smooth');
    const band = optBool(o, 'band') && !stacked;
    const colors = seriesColors(
      series.map((s) => s.key),
      optRecord(o, 'colors'),
    );
    const thresholds = parseThresholds(o.thresholds);
    const primary = series[0]?.unit ?? '';
    const rightUnit = series.find((s) => s.unit !== primary)?.unit;
    const units: Record<string, string> = {};
    const out: Record<string, unknown>[] = [];
    series.forEach((s, i) => {
      units[s.key] = s.unit;
      const axis = s.unit === primary ? 0 : 1;
      const color = colors[s.key];
      out.push({
        id: s.key,
        name: s.name,
        type: 'line',
        yAxisIndex: axis,
        showSymbol: false,
        sampling: 'lttb',
        smooth: smooth && style !== 'step',
        step: style === 'step' ? 'end' : false,
        stack: stacked ? `total${axis}` : undefined,
        areaStyle: style === 'area' || stacked ? { opacity: stacked ? 0.55 : 0.2 } : undefined,
        lineStyle: { width: 1.5, color },
        itemStyle: { color },
        emphasis: { focus: 'series' },
        data: s.points.map((p) => [p[0], p[1]]),
        markLine:
          i === 0 && thresholds.length
            ? {
                symbol: 'none',
                silent: true,
                data: thresholds.map((t) => ({
                  yAxis: t.value,
                  lineStyle: { color: t.color, type: 'dashed' },
                  label: { color: t.color, formatter: formatValue(t.value, s.unit), position: 'insideEndTop' },
                })),
              }
            : undefined,
      });
      if (band) {
        const common = { type: 'line', yAxisIndex: axis, showSymbol: false, silent: true, stack: `__band${i}`, lineStyle: { opacity: 0 }, smooth: false, tooltip: { show: false } };
        out.push({ ...common, id: `__lo${i}`, name: s.name, data: s.points.map((p) => [p[0], p[2]]) });
        out.push({ ...common, id: `__hi${i}`, name: s.name, areaStyle: { color, opacity: 0.15 }, data: s.points.map((p) => [p[0], p[3] - p[2]]) });
      }
    });
    const ax = axisStyle();
    const yMin = optNum(o, 'y_min');
    const yMax = optNum(o, 'y_max');
    const yAxis = [
      { type: 'value', scale: yMin === undefined, min: yMin, max: yMax, ...ax, axisLabel: { ...ax.axisLabel, formatter: (v: number) => formatValue(v, primary) } },
    ];
    if (rightUnit !== undefined) {
      yAxis.push({ type: 'value', scale: true, min: undefined, max: undefined, ...ax, splitLine: { ...ax.splitLine, show: false } as typeof ax.splitLine, axisLabel: { ...ax.axisLabel, formatter: (v: number) => formatValue(v, rightUnit) } });
    }
    const z = zoomRef.current ?? zoom;
    const span = extent.to - extent.from || 1;
    const start = z ? Math.max(0, ((z.from - extent.from) / span) * 100) : 0;
    const end = z ? Math.min(100, ((z.to - extent.from) / span) * 100) : 100;
    return {
      animation: false,
      grid: { left: 8, right: 12, top: 30, bottom: 44, containLabel: true },
      legend: { ...legendBase(), data: series.map((s) => s.name) },
      tooltip: { ...tooltipBase(), trigger: 'axis', formatter: timeTooltip(units, () => shown?.bucket_s ?? 0) },
      xAxis: { type: 'time', min: extent.from, max: extent.to, ...ax, splitLine: { show: false } },
      yAxis,
      dataZoom: [
        { type: 'inside', xAxisIndex: 0, start, end, filterMode: 'none' },
        { type: 'slider', xAxisIndex: 0, start, end, height: 16, bottom: 6, filterMode: 'none', showDetail: false, borderColor: 'transparent' },
      ],
      series: out,
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [series, extent?.from, extent?.to, JSON.stringify(o), zoom, shown?.bucket_s]);

  if (def.tags.length === 0) return <NeedTags />;
  const empty = series.every((s) => s.points.length === 0);
  return (
    <div className="hs-widget" ref={boxRef}>
      <div className="hs-overlay">
        {(detail.loading || overview.loading) && shown && <span className="hs-badge">…</span>}
        {shown && (
          <span className="hs-badge" title="Storage tier and bucket width of the displayed data">
            {shown.tier} · {formatBucket(shown.bucket_s)}
          </span>
        )}
        {zoom && (
          <button type="button" onClick={resetZoom} title="Reset zoom">
            Reset zoom
          </button>
        )}
      </div>
      <div className="hs-widget-chart">
        <EChart option={option} onInit={onInit} />
      </div>
      <WidgetState loading={overview.loading || px === undefined} error={overview.error ?? detail.error} empty={empty} />
    </div>
  );
}

export function LineEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <SelectOpt {...p} k="style" label="Style" dflt="line" choices={[['line', 'Line'], ['area', 'Area'], ['step', 'Step']]} />
      <RangeOpt {...p} />
      <NumberOpt {...p} k="y_min" label="Y min" />
      <NumberOpt {...p} k="y_max" label="Y max" />
      <CheckOpt {...p} k="stacked" label="Stacked" />
      <CheckOpt {...p} k="smooth" label="Smooth" />
      <CheckOpt {...p} k="band" label="Min/max band" />
      <ThresholdsOpt {...p} />
      <ColorsOpt {...p} />
    </Editor>
  );
}
