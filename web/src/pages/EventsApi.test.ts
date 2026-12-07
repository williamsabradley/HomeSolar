import { describe, expect, it } from 'vitest';
import { bannerEvents, type EventRow, fmtDuration, isInstant, kindLabel, type Rule, ruleError } from './EventsApi';

function ev(id: number, severity: EventRow['severity'], ts: string, extra: Partial<EventRow> = {}): EventRow {
  return {
    id,
    ts,
    severity,
    kind: 'fault',
    source: 'fault',
    code: null,
    tag: null,
    message: `e${id}`,
    value: null,
    data: {},
    cleared_at: null,
    acknowledged_at: null,
    acknowledged_by: null,
    active: true,
    ...extra,
  };
}

describe('events helpers', () => {
  it('banner shows unacknowledged warnings/faults, most severe then newest', () => {
    const list = [
      ev(1, 'warning', '2026-12-07T10:00:00Z'),
      ev(2, 'fault', '2026-12-07T09:00:00Z'),
      ev(3, 'info', '2026-12-07T11:00:00Z'),
      ev(4, 'fault', '2026-12-07T11:00:00Z', { acknowledged_at: '2026-12-07T11:01:00Z' }),
      ev(5, 'warning', '2026-12-07T10:30:00Z'),
      ev(6, 'fault', '2026-12-07T08:00:00Z', { active: false, cleared_at: '2026-12-07T08:05:00Z' }),
    ];
    expect(bannerEvents(list).map((e) => e.id)).toEqual([2, 5, 1]);
    expect(bannerEvents([])).toEqual([]);
  });

  it('one-off events are cleared at their own timestamp', () => {
    expect(isInstant(ev(1, 'info', '2026-12-07T10:00:00Z', { cleared_at: '2026-12-07T10:00:00.000Z' }))).toBe(true);
    expect(isInstant(ev(1, 'info', '2026-12-07T10:00:00Z', { cleared_at: '2026-12-07T10:00:05Z' }))).toBe(false);
    expect(isInstant(ev(1, 'info', '2026-12-07T10:00:00Z'))).toBe(false);
  });

  it('formats durations', () => {
    const t0 = '2026-12-07T10:00:00Z';
    expect(fmtDuration(t0, '2026-12-07T10:00:42Z')).toBe('42 s');
    expect(fmtDuration(t0, '2026-12-07T10:05:00Z')).toBe('5 min');
    expect(fmtDuration(t0, '2026-12-07T12:05:00Z')).toBe('2 h 5 min');
    expect(fmtDuration(t0, '2026-12-10T10:00:00Z')).toBe('3 d');
    expect(fmtDuration(t0, '2026-12-07T09:00:00Z')).toBe('0 s');
  });

  it('labels kinds and validates rules', () => {
    expect(kindLabel('grid_voltage')).toBe('Grid voltage');
    expect(kindLabel('custom')).toBe('custom');
    const tags = new Set(['pv_power']);
    const r: Rule = { id: '', tag: 'pv_power', op: '>', value: 1, for_s: 10, severity: 'info', message: '', enabled: true };
    expect(ruleError(r, tags)).toBeNull();
    expect(ruleError({ ...r, tag: '' }, tags)).toBe('Pick a tag');
    expect(ruleError({ ...r, value: NaN }, tags)).toMatch(/number/);
    expect(ruleError({ ...r, for_s: -1 }, tags)).toMatch(/Duration/);
  });
});
