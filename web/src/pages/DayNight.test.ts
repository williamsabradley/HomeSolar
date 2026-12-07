import { describe, expect, it } from 'vitest';
import { clampForProfile, type DnReport, type DnSlot, movingAverage, nightRuns, parseDate, presetRange } from './DayNightApi';
import { heatmapOption, nightTrendOption, periodBarsOption, profileOption, sourcesDonutOption, withAlpha, type DnColors } from './DayNightCharts';

const D = 86_400_000;
const C: DnColors = { solar: '#f5b301', gridDay: '#58a6ff88', gridNight: '#58a6ff', load: '#d2a8ff', export: '#3fb950', muted: '#888', panel: '#222' };

const stats = {
  day_load: 6,
  night_load: 4,
  total_load: 10,
  solar_to_home: 5,
  day_shortfall: 1,
  night_shortfall: 4,
  export: 8,
  night_covered_by_export_pct: 100,
  solar_fraction_pct: 50,
  day_hours: 12,
  night_hours: 12,
  avg_night_w: 333.3,
  peak_night_w: 500,
  base_load_w: 250,
};
const rep: DnReport = {
  period: 'day',
  from: 0,
  to: 2 * D,
  tz: 'Australia/Perth',
  tier: '1m',
  bucket_s: 60,
  pv_threshold_w: 50,
  rows: [
    { ...stats, start: 0, end: D, label: '2026-12-07' },
    { ...stats, start: D, end: 2 * D, label: '2026-12-08', night_load: 6 },
  ],
  totals: { ...stats, night_load: 10 },
};

const slot = (i: number, day: number | null): DnSlot => ({
  minute: i * 60,
  label: `${String(i).padStart(2, '0')}:00`,
  load_w: 400,
  solar_w: day ? 300 : 0,
  import_w: 100,
  export_w: 0,
  day_fraction: day,
  hours: 1,
});

describe('day/night helpers', () => {
  it('presets resolve to local midnights', () => {
    const now = new Date(2026, 11, 7, 15, 30);
    expect(presetRange('7d', now)).toEqual({ from: new Date(2026, 11, 1).getTime(), to: 'now' });
    expect(presetRange('this_month', now).from).toBe(new Date(2026, 11, 1).getTime());
    expect(presetRange('last_month', now)).toEqual({ from: new Date(2026, 10, 1).getTime(), to: new Date(2026, 11, 1).getTime() });
    expect(presetRange('12m', now).from).toBe(new Date(2026, 0, 1).getTime());
    const c = presetRange('custom', now, { from: '2026-11-02', to: '2026-11-05' });
    expect(c).toEqual({ from: new Date(2026, 10, 2).getTime(), to: new Date(2026, 10, 6).getTime() });
    // A "to" of today (or later) means now.
    expect(presetRange('custom', now, { from: '2026-11-02', to: '2026-12-07' }).to).toBe('now');
    expect(parseDate('bad')).toBeUndefined();
  });

  it('clamps profile ranges to 366 days', () => {
    const now = 1000 * D;
    expect(clampForProfile({ from: 0, to: 'now' }, now).from).toBeGreaterThan(now - 366 * D);
    expect(clampForProfile({ from: now - D, to: 'now' }, now).from).toBe(now - D);
  });

  it('moving average uses a calendar window and skips nulls', () => {
    const pts = [0, 1, 2, 3, 4, 5, 6, 7, 8].map((i) => ({ start: i * D, value: i === 2 ? null : i }));
    const ma = movingAverage(pts, 7);
    expect(ma[0]).toBe(0);
    expect(ma[2]).toBe(0.5);
    // day 8 window: days 2..8 → 3..8 (2 is null)
    expect(ma[8]).toBeCloseTo((3 + 4 + 5 + 6 + 7 + 8) / 6);
    expect(movingAverage([{ start: 0, value: null }], 7)).toEqual([null]);
  });

  it('finds night runs', () => {
    const slots = [slot(0, 0), slot(1, null), slot(2, 1), slot(3, 0.8), slot(4, 0.2)];
    expect(nightRuns(slots)).toEqual([
      [0, 1],
      [4, 4],
    ]);
    expect(nightRuns([])).toEqual([]);
  });

  it('withAlpha', () => {
    expect(withAlpha('#58a6ff', 0.5)).toBe('rgba(88, 166, 255, 0.5)');
    expect(withAlpha('red', 0.5)).toBe('red');
  });
});

describe('day/night chart options', () => {
  it('stacks solar, day grid and night grid per period with an export line', () => {
    const o = periodBarsOption(rep, C);
    expect(o.xAxis.data).toEqual(['2026-12-07', '2026-12-08']);
    expect(o.series.map((s) => s.name)).toEqual(['Solar → home', 'Grid by day', 'Grid at night', 'Exported']);
    expect(o.series[2].data).toEqual([4, 4]);
    expect(o.series[3].type).toBe('line');
  });

  it('donut covers the three sources', () => {
    const o = sourcesDonutOption(rep, C);
    expect(o.series[0].data.map((d) => d.value)).toEqual([5, 1, 4]);
  });

  it('profile shades night stretches', () => {
    const p = { from: 0, to: D, tz: 'UTC', tier: '1m', bucket: 60, pv_threshold_w: 50, days: 1, slots: [slot(0, 0), slot(1, 1), slot(2, 0)] };
    const o = profileOption(p, C);
    expect((o.series[0] as { markArea?: { data: unknown } }).markArea?.data).toEqual([
      [{ xAxis: '00:00' }, { xAxis: '01:00' }],
      [{ xAxis: '02:00' }, { xAxis: '02:00' }],
    ]);
    expect(o.series[2].data).toEqual([400, 400, 400]);
  });

  it('heatmap maps cells to [hour, date, value]', () => {
    const h = { from: 0, to: D, tz: 'UTC', tier: '1m', pv_threshold_w: 50, dates: ['2026-12-07'], cells: [[0, 3, 400, 380, 0]] as [number, number, number, number, number][], max_load_w: 400 };
    expect(heatmapOption(h, 'load', C).series[0].data).toEqual([[3, 0, 400]]);
    expect(heatmapOption(h, 'import', C).series[0].data).toEqual([[3, 0, 380]]);
  });

  it('night trend has bars, a moving average and avg W', () => {
    const o = nightTrendOption(rep.rows, C);
    expect(o.series[0].data).toEqual([4, 6]);
    expect(o.series[1].data).toEqual([4, 5]);
    expect(o.series[2].data).toEqual([333.3, 333.3]);
  });
});
