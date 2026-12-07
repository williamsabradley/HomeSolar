import { useMemo } from 'react';
import EChart from '../components/EChart';
import type { SeriesPoint, Tag } from '../api/types';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useLatest, useSeries, useTagMeta } from './lib/data';
import { energyOverRange, seriesStats } from './lib/energy';
import { formatAge, scaleValue } from './lib/format';
import { optBool, optNum, optRecord, optStr, parseThresholds, thresholdColor } from './lib/options';
import { colorForKey, cssVar } from './lib/palette';
import { CheckOpt, Editor, NumberOpt, SelectOpt, TextOpt, ThresholdsOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

type Mode = 'latest' | 'avg' | 'max' | 'energy';

/** Value of a period for a stat: mean, max or energy (kWh, for power/counter/daily tags). */
export function periodValue(points: SeriesPoint[], mode: Mode, kind: Tag['kind'] | undefined, unit: string, bucketS: number): number | undefined {
  if (mode === 'energy') return energyOverRange(points, kind, unit, bucketS);
  const st = seriesStats(points);
  if (!st) return undefined;
  return mode === 'max' ? st.max : mode === 'latest' ? st.last : st.avg;
}

/** Relative change in percent, undefined when the base is ~0. */
export function pctChange(cur: number | undefined, prev: number | undefined): number | undefined {
  if (cur === undefined || prev === undefined || !Number.isFinite(cur) || !Number.isFinite(prev) || Math.abs(prev) < 1e-9) return undefined;
  return ((cur - prev) / Math.abs(prev)) * 100;
}

/** Big number with unit, sparkline over the last N hours and optional change vs the previous N hours. */
export default function StatWidget({ def }: WidgetProps) {
  const o = def.options;
  const key = def.tags[0];
  const hours = Math.max(1, Math.round(optNum(o, 'hours', 24))); // server durations are integers
  const mode = optStr<Mode>(o, 'value', 'latest');
  const compare = optBool(o, 'compare');
  const sparkline = optBool(o, 'sparkline', true);
  const decimals = optNum(o, 'decimals');
  const meta = useTagMeta(def.tags);
  const latest = useLatest();
  // One fetch covers both the current and (when comparing) the previous period.
  const fetchHours = compare ? hours * 2 : hours;
  const res = useSeries(key ? [key] : [], { from: `now-${fetchHours}h`, to: 'now' }, compare ? 240 : 120, {
    refreshMs: 60_000,
    enabled: sparkline || compare || mode !== 'latest',
  });

  const s = res.data?.series[0];
  const tagUnit = s?.unit ?? latest.data?.get(key ?? '')?.unit ?? meta?.get(key ?? '')?.unit ?? '';
  const kind = meta?.get(key ?? '')?.kind;
  const split = res.data ? res.data.to - hours * 3_600_000 : 0;
  const cur = useMemo(() => (s ? s.points.filter((p) => p[0] >= split) : []), [s, split]);
  const prev = useMemo(() => (s && compare ? s.points.filter((p) => p[0] < split) : []), [s, split, compare]);

  const row = key ? latest.data?.get(key) : undefined;
  const valueUnit = mode === 'energy' ? 'kWh' : tagUnit;
  const value = mode === 'latest' ? row?.value : periodValue(cur, mode, kind, tagUnit, res.data?.bucket_s ?? 0);
  const prevValue = compare ? (mode === 'latest' ? periodValue(prev, 'avg', kind, tagUnit, 0) : periodValue(prev, mode, kind, tagUnit, res.data?.bucket_s ?? 0)) : undefined;
  const curForDelta = mode === 'latest' ? periodValue(cur, 'avg', kind, tagUnit, 0) : value;
  const delta = compare ? pctChange(curForDelta, prevValue) : undefined;

  const base = optRecord(o, 'colors')[key ?? ''] || (key ? colorForKey(key) : cssVar('--text'));
  const color = thresholdColor(value, parseThresholds(o.thresholds), base);
  const unit = optStr(o, 'unit', valueUnit);
  const sv = scaleValue(value, unit, decimals);

  const option = useMemo(
    () => ({
      animation: false,
      grid: { left: 0, right: 0, top: 4, bottom: 0 },
      xAxis: { type: 'time', show: false },
      yAxis: { type: 'value', show: false, scale: true },
      tooltip: { show: false },
      series: [
        {
          type: 'line',
          showSymbol: false,
          smooth: true,
          lineStyle: { width: 1.5, color: base },
          areaStyle: { color: base, opacity: 0.15 },
          data: cur.map((p) => [p[0], p[1]]),
        },
      ],
    }),
    [cur, base],
  );

  if (!key) return <NeedTags />;
  const loading = mode === 'latest' ? latest.loading : res.loading;
  const error = mode === 'latest' ? (latest.data ? undefined : latest.error) : res.error;
  return (
    <div className="hs-widget">
      <div className="hs-stat">
        <div className="hs-stat-value" style={{ color }}>
          {sv.text}
          {sv.unit && <span className="hs-stat-unit">{sv.unit}</span>}
        </div>
        <div className="hs-stat-delta">
          {delta !== undefined && (
            <span className={delta >= 0 ? 'hs-stat-delta up' : 'hs-stat-delta down'}>
              {delta >= 0 ? '▲' : '▼'} {Math.abs(delta).toFixed(1)}%{' '}
            </span>
          )}
          {compare && <span>vs previous {hours}h</span>}
          {!compare && mode !== 'latest' && <span>{mode === 'energy' ? 'energy' : mode} over {hours}h</span>}
          {!compare && mode === 'latest' && row && <span>{formatAge(row.ts)} ago</span>}
        </div>
        {sparkline && (
          <div className="hs-stat-spark">
            <EChart option={option} style={{ minHeight: 40 }} />
          </div>
        )}
      </div>
      <WidgetState loading={loading} error={error} empty={value === undefined} emptyText={loading ? 'Loading…' : `No value for ${key}`} />
    </div>
  );
}

export function StatEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <SelectOpt
        {...p}
        k="value"
        label="Value"
        dflt="latest"
        choices={[['latest', 'Latest'], ['avg', 'Average over period'], ['max', 'Max over period'], ['energy', 'Energy over period (kWh)']]}
      />
      <NumberOpt {...p} k="hours" label="Period / sparkline (hours)" placeholder="24" min={1} />
      <NumberOpt {...p} k="decimals" label="Decimals" min={0} max={6} step={1} />
      <TextOpt {...p} k="unit" label="Unit override" placeholder="auto" />
      <CheckOpt {...p} k="sparkline" label="Sparkline" dflt />
      <CheckOpt {...p} k="compare" label="Delta vs previous period" />
      <ThresholdsOpt {...p} label="Color thresholds (value:color, …)" />
    </Editor>
  );
}
