import { describe, expect, it } from 'vitest';
import {
  assignAxes,
  compareShift,
  decodeTag,
  decodeUrlState,
  encodeTag,
  encodeUrlState,
  exportUrl,
  followRange,
  lineWidget,
  newTrendTag,
  normaliseConfig,
  rangePreset,
  refreshMsFor,
  shiftRange,
  tierLabel,
  toTrendRange,
  type TrendTag,
} from './TrendsApi';

const H = 3_600_000;

describe('URL state', () => {
  it('round-trips tags, range and compare', () => {
    const tags: TrendTag[] = [
      newTrendTag('pv_power'),
      { key: 'load_power', axis: 'right', style: 'area', show_minmax: false, color: '#D2A8FF' },
    ];
    const p = encodeUrlState({ tags, range: { from: 'now-24h', to: 'now' }, compare: 'week' });
    expect(p.get('tags')).toBe('pv_power,load_power~area~r~nb~d2a8ff');
    expect(p.get('from')).toBe('now-24h');
    expect(p.get('to')).toBe('now');
    const back = decodeUrlState(new URLSearchParams(p.toString()));
    expect(back.tags).toEqual([tags[0], { ...tags[1], color: '#d2a8ff' }]);
    expect(back.range).toEqual({ from: 'now-24h', to: 'now' });
    expect(back.compare).toBe('week');
    expect(back.trend).toBeUndefined();
  });

  it('decodes absolute ranges, defaults and junk', () => {
    const s = decodeUrlState(new URLSearchParams('tags=pv_power,,bad key,pv_power,ac_power~step~l&from=1700000000000&to=1700003600000&trend=7'));
    expect(s.tags?.map((t) => t.key)).toEqual(['pv_power', 'ac_power']);
    expect(s.tags?.[1]).toMatchObject({ style: 'step', axis: 'left', show_minmax: true });
    expect(s.range).toEqual({ from: 1700000000000, to: 1700003600000 });
    expect(s.trend).toBe(7);
    // `to` defaults to now; invalid times are ignored; ISO dates become epoch ms.
    expect(decodeUrlState(new URLSearchParams('from=now-6h')).range).toEqual({ from: 'now-6h', to: 'now' });
    expect(decodeUrlState(new URLSearchParams('from=all')).range).toEqual({ from: 'all', to: 'now' });
    expect(decodeUrlState(new URLSearchParams('from=all&to=1700000000000')).range).toBeUndefined();
    expect(decodeUrlState(new URLSearchParams('from=garbage')).range).toBeUndefined();
    expect(decodeUrlState(new URLSearchParams('from=2026-01-01T00:00:00Z&to=now')).range).toEqual({ from: Date.parse('2026-01-01T00:00:00Z'), to: 'now' });
    expect(decodeUrlState(new URLSearchParams('compare=year')).compare).toBeUndefined();
    expect(decodeUrlState(new URLSearchParams('')).tags).toBeUndefined();
  });

  it('encodes single tags compactly', () => {
    expect(encodeTag(newTrendTag('pv_power'))).toBe('pv_power');
    expect(decodeTag('pv_power~bar~f5b301')).toEqual({ key: 'pv_power', axis: 'auto', style: 'bar', show_minmax: true, color: '#f5b301' });
    expect(decodeTag('')).toBeUndefined();
  });
});

describe('axis assignment by unit', () => {
  it('shares one axis per unit, first unit left, others right', () => {
    const { axes, index } = assignAxes([
      { key: 'pv_power', unit: 'W', axis: 'auto' },
      { key: 'load_power', unit: 'W', axis: 'auto' },
      { key: 'pv1_voltage', unit: 'V', axis: 'auto' },
      { key: 'temp', unit: '°C', axis: 'auto' },
    ]);
    expect(axes.map((a) => [a.unit, a.side, a.offset])).toEqual([
      ['W', 'left', 0],
      ['V', 'right', 0],
      ['°C', 'right', 56],
    ]);
    expect(index).toEqual({ pv_power: 0, load_power: 0, pv1_voltage: 1, temp: 2 });
  });

  it('honours explicit sides; auto tags join their unit', () => {
    const { axes, index } = assignAxes([
      { key: 'v', unit: 'V', axis: 'auto' },
      { key: 'p', unit: 'W', axis: 'right' },
      { key: 'p2', unit: 'W', axis: 'auto' },
      { key: 'f', unit: 'Hz', axis: 'left' },
    ]);
    expect(axes.map((a) => [a.unit, a.side, a.offset])).toEqual([
      ['W', 'right', 0],
      ['Hz', 'left', 0],
      ['V', 'right', 56],
    ]);
    expect(index).toEqual({ p: 0, f: 1, p2: 0, v: 2 });
  });

  it('splits a unit forced onto both sides', () => {
    const { axes, index } = assignAxes([
      { key: 'a', unit: 'W', axis: 'left' },
      { key: 'b', unit: 'W', axis: 'right' },
    ]);
    expect(axes.length).toBe(2);
    expect(index).toEqual({ a: 0, b: 1 });
  });
});

describe('ranges', () => {
  const now = Date.UTC(2026, 5, 15, 12);
  it('steps periods and returns to follow mode', () => {
    const prev = shiftRange({ from: 'now-24h', to: 'now' }, -1, now);
    expect(prev).toEqual({ from: now - 48 * H, to: now - 24 * H });
    expect(shiftRange(prev, 1, now)).toEqual({ from: 'now-24h', to: 'now' });
    expect(shiftRange({ from: now - 10 * H, to: now - 5 * H }, 1, now)).toEqual({ from: 'now-18000s', to: 'now' });
  });
  it('maps presets', () => {
    expect(rangePreset({ from: 'now-7d', to: 'now' })).toBe('7d');
    expect(rangePreset({ from: 'now-3h', to: 'now' })).toBeUndefined();
    expect(toTrendRange({ from: 'now-1y', to: 'now' })).toEqual({ preset: '1y' });
    expect(toTrendRange({ from: 5, to: 9 })).toEqual({ from: 5, to: 9 });
    expect(followRange(6 * H)).toEqual({ from: 'now-6h', to: 'now' });
  });
  it('computes compare shifts', () => {
    expect(compareShift('day', now)).toBe(24 * H);
    expect(compareShift('week', now)).toBe(7 * 24 * H);
    const m = compareShift('month', new Date(2026, 2, 31, 10).getTime());
    // 31 March -> 28 February (clamped to the month's last day)
    expect(new Date(new Date(2026, 2, 31, 10).getTime() - m).getDate()).toBe(28);
    expect(compareShift('off', now)).toBe(0);
  });
  it('refreshes proportionally to the span', () => {
    expect(refreshMsFor(H)).toBe(12_000);
    expect(refreshMsFor(60_000)).toBe(10_000);
    expect(refreshMsFor(365 * 24 * H)).toBe(300_000);
  });
});

describe('labels and config', () => {
  it('labels tiers', () => {
    expect(tierLabel('raw', 5)).toBe('raw 5 s');
    expect(tierLabel('raw', 120)).toBe('2 min avg (raw)');
    expect(tierLabel('1m', 60)).toBe('1 min avg');
    expect(tierLabel('1h', 3600)).toBe('1 h avg');
    expect(tierLabel('1d', 86400)).toBe('1 d avg');
  });
  it('builds export URLs', () => {
    expect(exportUrl(['a', 'b'], 1.4, 2.6, '1m', true)).toBe('/api/trends/export.csv?tags=a%2Cb&from=1&to=3&tier=1m&minmax=1');
    expect(exportUrl(['a'], 1, 2, undefined, false)).toBe('/api/trends/export.csv?tags=a&from=1&to=2');
  });
  it('normalises saved configs', () => {
    const c = normaliseConfig({ tags: [{ key: 'x' } as TrendTag], range: { preset: '7d' } });
    expect(c.tags[0]).toEqual(newTrendTag('x'));
    expect(c.range).toEqual({ from: 'now-7d', to: 'now' });
    expect(c.compare).toBe('off');
  });
  it('builds a dashboard line widget', () => {
    const tags: TrendTag[] = [
      { ...newTrendTag('pv_power'), color: '#ff0000', style: 'area' },
      { ...newTrendTag('load_power'), style: 'area', show_minmax: false },
    ];
    const w = lineWidget(tags, { from: 'now-7d', to: 'now' });
    expect(w).toEqual({ type: 'line', tags: ['pv_power', 'load_power'], w: 12, h: 5, options: { range: '7d', band: true, colors: { pv_power: '#ff0000' }, style: 'area' } });
    const abs = lineWidget([newTrendTag('x')], { from: 1000, to: 5000 });
    expect(abs.options).toEqual({ range: { from: 1000, to: 5000 }, band: true, style: 'line' });
    const all = lineWidget([newTrendTag('x')], { from: 'all', to: 'now' }, 42);
    expect(all.options.range).toEqual({ from: 42, to: 'now' });
    // A following non-preset range keeps sliding.
    const rel = lineWidget([newTrendTag('x')], { from: 'now-172800s', to: 'now' });
    expect(rel.options.range).toEqual({ from: 'now-172800s', to: 'now' });
  });
});
