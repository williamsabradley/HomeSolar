import { describe, expect, it } from 'vitest';
import { daylightWindow, displayUnit, type ForecastPoint, hasPrediction, isSolarTag, labelsFor } from './ForecastApi';

const H = 3_600_000;

function day(values: (number | null)[]): ForecastPoint[] {
  return values.map((v, i) => ({ t: i * H, predicted: v, low: v, high: v, actual: null }));
}

describe('forecast helpers', () => {
  it('finds the daylight window with padding', () => {
    const v: number[] = Array.from({ length: 24 }, (_, h) => (h >= 6 && h <= 17 ? 1000 : 0));
    // 06:00 .. 18:00, padded by 2 h each side.
    expect(daylightWindow(day(v), 60)).toEqual([4 * H, 20 * H]);
    // Below 1% of the peak counts as night.
    v[5] = 5;
    expect(daylightWindow(day(v), 60)).toEqual([4 * H, 20 * H]);
    v[5] = 50;
    expect(daylightWindow(day(v), 60)).toEqual([3 * H, 20 * H]);
    // Clamped to the day.
    expect(daylightWindow(day(Array(24).fill(1)), 60)).toEqual([0, 24 * H]);
    expect(daylightWindow(day(Array(24).fill(0)), 60)).toBeNull();
    expect(daylightWindow([], 60)).toBeNull();
  });

  it('uses actual values too', () => {
    const pts = day(Array(24).fill(null));
    pts[12].actual = 2000;
    expect(daylightWindow(pts, 60, 0.01, 0)).toEqual([12 * H, 13 * H]);
  });

  it('labels presets and other tags', () => {
    expect(labelsFor('pv_power')).toEqual({
      title: 'Solar generation forecast',
      actual: 'Actual generation',
      predicted: 'Predicted generation',
    });
    expect(labelsFor('load_power').predicted).toBe('Predicted consumption');
    expect(labelsFor('grid_export_power').title).toBe('Grid export forecast');
    expect(labelsFor('inverter_temp', 'Inverter Temperature').actual).toBe('Actual Inverter Temperature');
  });

  it('classifies tags and units', () => {
    expect(isSolarTag('pv_power')).toBe(true);
    expect(isSolarTag('ac_power')).toBe(true);
    expect(isSolarTag('load_power')).toBe(false);
    expect(displayUnit('W')).toEqual({ unit: 'kW', div: 1000 });
    expect(displayUnit('°C')).toEqual({ unit: '°C', div: 1 });
  });

  it('detects missing history', () => {
    expect(hasPrediction(undefined)).toBe(false);
    const base = {
      tag: 'pv_power', name: '', unit: 'W', method: 'week' as const, date: '2026-12-07', tz: 'UTC', bucket_min: 60,
      dates_used: [], window_days: 7, predicted_kwh: null, actual_kwh_so_far: null, remaining_predicted_kwh: null,
    };
    expect(hasPrediction({ ...base, days_used: 0, points: day([null]) })).toBe(false);
    expect(hasPrediction({ ...base, days_used: 1, points: day([1]) })).toBe(true);
  });
});
