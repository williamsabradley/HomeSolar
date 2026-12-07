import { describe, expect, it } from 'vitest';
import { applyPreset, centsPerKwh, cumulative, daysLabel, importGaps, money, type Preset, type Tariff } from './CostsApi';

const base: Tariff = {
  plan_name: 'A1',
  currency: 'AUD',
  gst_included: true,
  supply_c_per_day: 119.24,
  import_periods: [{ name: 'Any time', c_per_kwh: 33.26, days: [0, 1, 2, 3, 4, 5, 6], start: '00:00', end: '00:00' }],
  export_periods: [{ name: 'Peak', c_per_kwh: 10, start: '15:00', end: '21:00' }],
  export_daily_cap_kwh: 50,
  effective_from: '2026-07-01',
  note: '',
};

describe('costs helpers', () => {
  it('formats money and rates', () => {
    expect(money(1234.5)).toBe('$1,234.50');
    expect(money(-1.2)).toBe('−$1.20');
    expect(money(null)).toBe('–');
    expect(centsPerKwh(0.3326)).toBe('33.3c');
    expect(centsPerKwh(0.1)).toBe('10c');
  });

  it('finds import coverage gaps incl. midnight wrap and weekdays', () => {
    expect(importGaps(base.import_periods)).toEqual([]);
    const tou = [
      { name: 'Night', c_per_kwh: 10, days: [0, 1, 2, 3, 4, 5, 6], start: '21:00', end: '09:00' },
      { name: 'Day', c_per_kwh: 30, days: [0, 1, 2, 3, 4], start: '09:00', end: '21:00' },
    ];
    expect(importGaps(tou)).toEqual(['Sat 09:00–21:00', 'Sun 09:00–21:00']);
    expect(importGaps([{ ...tou[1], days: [0, 1, 2, 3, 4, 5, 6], end: '24:00', start: '00:00' }])).toEqual([]);
  });

  it('applies presets by scope', () => {
    const exp: Preset = {
      id: 'debs',
      name: 'DEBS',
      description: '',
      applies: 'export',
      placeholder: false,
      tariff: { ...base, plan_name: 'other', export_periods: [], export_daily_cap_kwh: null },
    };
    const t = applyPreset(base, exp);
    expect(t.plan_name).toBe('A1');
    expect(t.export_periods).toEqual([]);
    expect(t.export_daily_cap_kwh).toBeNull();
    const imp = applyPreset(base, { ...exp, applies: 'import', tariff: { ...base, plan_name: 'X', supply_c_per_day: 1 } });
    expect(imp.plan_name).toBe('X');
    expect(imp.supply_c_per_day).toBe(1);
    expect(imp.export_daily_cap_kwh).toBe(50);
  });

  it('labels days and accumulates', () => {
    expect(daysLabel([0, 1, 2, 3, 4])).toBe('Mon–Fri');
    expect(daysLabel([6, 5])).toBe('Sat, Sun');
    expect(daysLabel([0, 1, 2, 3, 4, 5, 6])).toBe('Every day');
    expect(cumulative([1.1, 2.2, 3.3])).toEqual([1.1, 3.3, 6.6]);
  });
});
