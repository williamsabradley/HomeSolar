import { describe, expect, it } from 'vitest';
import type { SeriesPoint } from '../api/types';
import { clampPoints, isLive, parseDuration, parseOverride, rangeToMs, resolveRange, toMs } from './lib/range';
import { formatAge, formatBucket, formatKWh, formatValue, scaleFor } from './lib/format';
import { colorForKey, PALETTE, seriesColors, tagFamily } from './lib/palette';
import { aggregateBuckets, autoBucket, bucketStart, energyOverRange, nextBucket, pointsForBucket, seriesStats } from './lib/energy';
import { allocateFlows, resolveFlowTags } from './lib/flow';
import { optNum, optStr, parseThresholds, thresholdColor, withOption } from './lib/options';
import { joinSeries, mergeDetail } from './lib/series';
import { parseInline, parseMarkdown } from './lib/markdown';

const H = 3_600_000;
const local = (y: number, mo: number, d: number, h = 0, mi = 0) => new Date(y, mo - 1, d, h, mi).getTime();
const pt = (ts: number, avg: number, min = avg, max = avg): SeriesPoint => [ts, avg, min, max];

describe('range', () => {
  const dash = { from: 'now-24h', to: 'now' };
  it('override wins over the dashboard range', () => {
    expect(resolveRange(dash, '7d')).toEqual({ from: 'now-7d', to: 'now' });
    expect(resolveRange(dash, 'now-30d')).toEqual({ from: 'now-30d', to: 'now' });
    expect(resolveRange(dash, { from: 1000, to: 2000 })).toEqual({ from: 1000, to: 2000 });
  });
  it('falls back to the dashboard range for empty/invalid overrides', () => {
    expect(resolveRange(dash, '')).toBe(dash);
    expect(resolveRange(dash, undefined)).toBe(dash);
    expect(resolveRange(dash, 'bogus')).toBe(dash);
    expect(resolveRange(dash, 'now')).toBe(dash);
    expect(resolveRange(undefined)).toEqual({ from: 'now-24h', to: 'now' });
    expect(parseOverride(42)).toBeUndefined();
  });
  it('converts endpoints to ms', () => {
    const now = 1_700_000_000_000;
    expect(toMs('now', now)).toBe(now);
    expect(toMs('now-6h', now)).toBe(now - 6 * H);
    expect(toMs('now-2w', now)).toBe(now - 14 * 24 * H);
    expect(toMs(123, now)).toBe(123);
    expect(toMs('456', now)).toBe(456);
    expect(toMs('2024-01-01T00:00:00Z', now)).toBe(Date.UTC(2024, 0, 1));
    expect(rangeToMs({ from: 'now-1h', to: 'now' }, now)).toEqual({ from: now - H, to: now });
    expect(parseDuration('15m')).toBe(900_000);
    expect(parseDuration('x')).toBeUndefined();
    expect(parseDuration('1.5h')).toBeUndefined();
    expect(parseOverride('now-0.5d')).toBeUndefined();
  });
  it('live detection and point clamping', () => {
    expect(isLive({ from: 'now-1h', to: 'now' })).toBe(true);
    expect(isLive({ from: 1, to: 2 })).toBe(false);
    expect(clampPoints(3)).toBe(10);
    expect(clampPoints(1e6)).toBe(20000);
    expect(clampPoints(NaN)).toBe(1000);
    expect(clampPoints(812.4)).toBe(812);
  });
});

describe('format', () => {
  it('auto-scales W to kW/MW', () => {
    expect(formatValue(950, 'W')).toBe('950 W');
    expect(formatValue(2534, 'W')).toBe('2.53 kW');
    expect(formatValue(12_500, 'W')).toBe('12.5 kW');
    expect(formatValue(-3200, 'W')).toBe('-3.20 kW');
    expect(formatValue(2.5e6, 'W')).toBe('2.50 MW');
    expect(scaleFor(1500, 'W')).toEqual({ factor: 1000, unit: 'kW' });
    expect(scaleFor(1500, 'V')).toEqual({ factor: 1, unit: 'V' });
  });
  it('energy and other units', () => {
    expect(formatValue(1234, 'kWh')).toBe('1.23 MWh');
    expect(formatKWh(12.345)).toBe('12.3 kWh');
    expect(formatKWh(0.25)).toBe('250 Wh');
    expect(formatKWh(0)).toBe('0 kWh');
    expect(formatValue(55, '%')).toBe('55.0%');
    expect(formatValue(41.26, '°C', 1)).toBe('41.3°C');
    expect(formatValue(undefined, 'W')).toBe('– W');
    expect(formatValue(3, '')).toBe('3.00');
  });
  it('bucket and age labels', () => {
    expect(formatBucket(0)).toBe('raw');
    expect(formatBucket(60)).toBe('60s');
    expect(formatBucket(900)).toBe('15m');
    expect(formatBucket(3600)).toBe('1h');
    expect(formatBucket(86400 * 7)).toBe('7d');
    expect(formatBucket(86400)).toBe('1d');
    expect(formatBucket(43200)).toBe('12h');
    expect(formatAge(1000 - 5000, 1000)).toBe('5s');
    expect(formatAge(0, 3 * H)).toBe('3h');
  });
});

describe('palette', () => {
  it('maps tag families', () => {
    expect(tagFamily('pv_power')).toBe('solar');
    expect(tagFamily('ac_power')).toBe('solar');
    expect(tagFamily('battery_soc')).toBe('battery');
    expect(tagFamily('grid_import_power')).toBe('grid');
    expect(tagFamily('load_power')).toBe('load');
    expect(tagFamily('inverter_temp')).toBeUndefined();
  });
  it('uses CSS var fallbacks and avoids duplicate colors in one chart', () => {
    expect(colorForKey('pv_power')).toBe('#f5b301');
    const c = seriesColors(['pv1_power', 'pv2_power', 'load_power', 'inverter_temp']);
    expect(c.pv1_power).toBe('#f5b301');
    expect(c.pv2_power).not.toBe('#f5b301');
    expect(c.load_power).toBe('#d2a8ff');
    expect(PALETTE).toContain(c.inverter_temp);
    expect(new Set(Object.values(c)).size).toBe(4);
    expect(seriesColors(['pv_power'], { pv_power: '#123456' }).pv_power).toBe('#123456');
    expect(colorForKey('inverter_temp')).toBe(colorForKey('inverter_temp'));
  });
});

describe('buckets', () => {
  it('bucket starts are local and weeks start Monday', () => {
    const t = local(2024, 5, 15, 13, 47); // Wednesday
    expect(bucketStart(t, 'hour')).toBe(local(2024, 5, 15, 13));
    expect(bucketStart(t, 'day')).toBe(local(2024, 5, 15));
    expect(bucketStart(t, 'week')).toBe(local(2024, 5, 13));
    expect(bucketStart(t, 'month')).toBe(local(2024, 5, 1));
    expect(nextBucket(local(2024, 12, 1), 'month')).toBe(local(2025, 1, 1));
  });
  it('auto bucket and points', () => {
    expect(autoBucket(24 * H)).toBe('hour');
    expect(autoBucket(7 * 24 * H)).toBe('day');
    expect(autoBucket(90 * 24 * H)).toBe('week');
    expect(autoBucket(365 * 24 * H)).toBe('month');
    expect(pointsForBucket(24 * H, 'hour')).toBe(24);
    expect(pointsForBucket(30 * 24 * H, 'week')).toBe(30);
  });
  it('gauge tags average per bucket', () => {
    const d = local(2024, 5, 1);
    const r = aggregateBuckets([pt(d, 100), pt(d + 30 * 60_000, 300), pt(d + H, 50)], 'gauge', 'hour');
    expect(r).toEqual([
      { start: d, value: 200 },
      { start: d + H, value: 50 },
    ]);
  });
  it('counter tags give per-bucket deltas of last values', () => {
    const d = local(2024, 5, 1);
    // [ts, last, min, max] — counter: avg slot holds the bucket's last value.
    const pts = [pt(d, 101, 100, 101), pt(d + 12 * H, 105, 101, 105), pt(d + 24 * H, 106, 105, 106), pt(d + 36 * H, 110, 106, 110)];
    const r = aggregateBuckets(pts, 'counter', 'day');
    // Day 1: first bucket, baseline is its own first value (min 100) → 105 - 100 = 5. Day 2: 110 - 105 = 5.
    expect(r).toEqual([
      { start: d, value: 5 },
      { start: d + 24 * H, value: 5 },
    ]);
  });
  it('counter reset falls back to the in-bucket increase', () => {
    const d = local(2024, 5, 1);
    const r = aggregateBuckets([pt(d, 500, 490, 500), pt(d + 24 * H, 3, 0, 3)], 'counter', 'day');
    expect(r[1].value).toBe(3);
  });
  it('daily tags use the end-of-day maximum, summed for weeks', () => {
    const mon = local(2024, 5, 13);
    const pts = [pt(mon + 10 * H, 4, 0, 4), pt(mon + 20 * H, 12, 4, 12), pt(mon + 30 * H, 3, 0, 3), pt(mon + 44 * H, 9, 3, 9)];
    expect(aggregateBuckets(pts, 'daily', 'day')).toEqual([
      { start: mon, value: 12 },
      { start: mon + 24 * H, value: 9 },
    ]);
    expect(aggregateBuckets(pts, 'daily', 'week')).toEqual([{ start: mon, value: 21 }]);
  });
  it('daily tags per hour restart at midnight', () => {
    const d = local(2024, 5, 1, 22);
    const pts = [pt(d, 10, 9, 10), pt(d + H, 12, 10, 12), pt(d + 2 * H, 0.5, 0, 0.5)];
    expect(aggregateBuckets(pts, 'daily', 'hour').map((b) => b.value)).toEqual([1, 2, 0.5]);
  });
});

describe('energy over range', () => {
  it('integrates power gauges', () => {
    // 2 kW for 3 hourly buckets = 6 kWh
    expect(energyOverRange([pt(0, 2000), pt(H, 2000), pt(2 * H, 2000)], 'gauge', 'W', 3600)).toBeCloseTo(6);
    // raw samples: left Riemann sum over the gaps (1 kW for 30 min)
    expect(energyOverRange([pt(0, 1000), pt(H / 2, 1000)], 'gauge', 'W', 0)).toBeCloseTo(0.5);
    expect(energyOverRange([pt(0, 230)], 'gauge', 'V', 60)).toBeUndefined();
  });
  it('counter: sum of positive increments', () => {
    expect(energyOverRange([pt(0, 101, 100, 101), pt(H, 104), pt(2 * H, 2), pt(3 * H, 5)], 'counter', 'kWh', 3600)).toBeCloseTo(1 + 3 + 3);
    expect(energyOverRange([pt(0, 1000, 1000, 1000), pt(H, 3000)], 'counter', 'Wh', 3600)).toBeCloseTo(2);
  });
  it('daily: end-of-day values minus the starting value', () => {
    const d = local(2024, 5, 1);
    const pts = [pt(d + 10 * H, 5, 4, 5), pt(d + 20 * H, 12, 5, 12), pt(d + 34 * H, 7, 0, 7)];
    expect(energyOverRange(pts, 'daily', 'kWh', 3600)).toBeCloseTo(12 + 7 - 4);
  });
  it('stats', () => {
    expect(seriesStats([pt(0, 2, 1, 3), pt(1, 4, 0, 9)])).toEqual({ min: 0, avg: 3, max: 9, last: 4 });
    expect(seriesStats([])).toBeUndefined();
  });
});

describe('energy flow', () => {
  it('pv feeds load first, then charge, then export', () => {
    const { flows, unallocated } = allocateFlows({ pv: 5000, grid: 0, battery: 0 }, { load: 1500, charge: 2000, export: 1500 });
    expect(flows).toEqual([
      { from: 'pv', to: 'load', value: 1500 },
      { from: 'pv', to: 'charge', value: 2000 },
      { from: 'pv', to: 'export', value: 1500 },
    ]);
    expect(unallocated).toEqual({});
  });
  it('night: battery then grid supply the load', () => {
    const { flows } = allocateFlows({ pv: 0, battery: 800, grid: 400 }, { load: 1200, charge: 0, export: 0 });
    expect(flows).toEqual([
      { from: 'battery', to: 'load', value: 800 },
      { from: 'grid', to: 'load', value: 400 },
    ]);
  });
  it('reports unallocated source power', () => {
    expect(allocateFlows({ pv: 1000 }, { load: 900 }).unallocated).toEqual({ pv: 100 });
  });
  it('resolves role tags from options, def.tags and defaults', () => {
    const r = resolveFlowTags(['my_pv_power', 'house_load'], { export: 'x_exp' }, new Set(['ac_power']));
    expect(r.pv).toBe('my_pv_power');
    expect(r.load).toBe('house_load');
    expect(r.export).toBe('x_exp');
    expect(r.grid).toBe('grid_import_power');
    expect(resolveFlowTags([], {}, new Set(['ac_power'])).pv).toBe('ac_power');
    expect(resolveFlowTags([], {}).pv).toBe('pv_power');
  });
});

describe('options', () => {
  it('reads typed options', () => {
    expect(optNum({ a: '5' }, 'a')).toBe(5);
    expect(optNum({ a: '' }, 'a', 7)).toBe(7);
    expect(optStr({}, 'x', 'dflt')).toBe('dflt');
  });
  it('parses thresholds from strings and arrays', () => {
    expect(parseThresholds('80:#f00, 50:#ff0')).toEqual([
      { value: 50, color: '#ff0' },
      { value: 80, color: '#f00' },
    ]);
    expect(parseThresholds([{ value: 1, color: 'red' }, { value: 'x' }])).toEqual([{ value: 1, color: 'red' }]);
    expect(parseThresholds('10')[0].value).toBe(10);
    const t = parseThresholds('50:#ff0, 80:#f00');
    expect(thresholdColor(40, t, 'base')).toBe('base');
    expect(thresholdColor(60, t, 'base')).toBe('#ff0');
    expect(thresholdColor(90, t, 'base')).toBe('#f00');
  });
  it('withOption sets and removes keys immutably', () => {
    const def = { id: 'a', type: 'line', title: '', tags: [], x: 0, y: 0, w: 1, h: 1, options: { a: 1 } };
    expect(withOption(def, 'b', 2).options).toEqual({ a: 1, b: 2 });
    expect(withOption(def, 'a', '').options).toEqual({});
    expect(def.options).toEqual({ a: 1 });
  });
});

describe('series helpers', () => {
  const s = (key: string, points: SeriesPoint[]) => ({ tag_id: 1, key, name: key, unit: 'W', points });
  it('mergeDetail splices the detail window into the overview', () => {
    const ov = [s('a', [pt(0, 1), pt(10, 1), pt(20, 1), pt(30, 1)])];
    const det = [s('a', [pt(10, 2), pt(15, 2), pt(20, 2)])];
    expect(mergeDetail(ov, det, { from: 10, to: 20 })[0].points.map((p) => p[0])).toEqual([0, 10, 15, 20, 30]);
    expect(mergeDetail(ov, undefined, null)).toBe(ov);
  });
  it('joinSeries joins on timestamp', () => {
    expect(joinSeries([pt(0, 1), pt(1, 2), pt(2, 3)], [pt(1, 20), pt(2, 30), pt(3, 40)])).toEqual([
      [2, 20, 1],
      [3, 30, 2],
    ]);
  });
});

describe('markdown', () => {
  it('parses inline marks', () => {
    expect(parseInline('a **b** *c* `d` [e](https://x.y)')).toEqual([
      { t: 'text', v: 'a ' },
      { t: 'b', v: 'b' },
      { t: 'text', v: ' ' },
      { t: 'i', v: 'c' },
      { t: 'text', v: ' ' },
      { t: 'code', v: 'd' },
      { t: 'text', v: ' ' },
      { t: 'a', v: 'e', href: 'https://x.y' },
    ]);
    expect(parseInline('[x](javascript:alert(1))')).toEqual([{ t: 'text', v: '[x](javascript:alert(1))' }]);
  });
  it('parses blocks', () => {
    const b = parseMarkdown('# Title\nline1\nline2\n\n- a\n- b');
    expect(b.map((x) => x.t)).toEqual(['h', 'p', 'ul']);
    expect(b[1].t === 'p' && b[1].lines.length).toBe(2);
    expect(b[2].t === 'ul' && b[2].items.length).toBe(2);
  });
});
