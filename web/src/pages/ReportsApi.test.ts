import { describe, expect, it } from 'vitest';
import { addMonths, periodCount, periodLabel, periodStart, presets, previousRange } from './ReportsApi';

describe('report date helpers', () => {
  it('finds period starts', () => {
    expect(periodStart('week', '2026-12-06')).toBe('2026-11-30'); // Sunday -> Monday
    expect(periodStart('week', '2026-12-07')).toBe('2026-12-07');
    expect(periodStart('month', '2026-12-07')).toBe('2026-12-01');
    expect(periodStart('year', '2026-12-07')).toBe('2026-01-01');
  });

  it('clamps month arithmetic', () => {
    expect(addMonths('2026-03-31', -1)).toBe('2026-02-28');
    expect(addMonths('2026-12-01', 1)).toBe('2027-01-01');
  });

  it('computes the previous range for compare mode', () => {
    expect(previousRange('day', '2026-12-01', '2026-12-07')).toEqual({ from: '2026-11-24', to: '2026-11-30' });
    expect(previousRange('month', '2026-01-15', '2026-12-07')).toEqual({ from: '2025-01-01', to: '2025-12-31' });
    expect(periodCount('week', '2026-11-30', '2026-12-07')).toBe(2);
  });

  it('labels and presets', () => {
    expect(periodLabel('month', '2026-12-01')).toBe('Dec 2026');
    expect(periodLabel('day', '2026-12-07')).toBe('Mon 7 Dec');
    const p = presets('2026-12-07');
    expect(p.find((x) => x.label === 'Last month')).toMatchObject({ from: '2026-11-01', to: '2026-11-30' });
  });
});
