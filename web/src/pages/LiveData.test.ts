import { describe, expect, it } from 'vitest';
import type { Latest } from '../api/types';
import { applyMessage, backoffMs, flowDuration, gridFlow, gridLabel, localMidnight, selfSufficiency, wsUrl } from './LiveData';
import { sortRows } from './LiveTable';

const row = (key: string, value: number, ts = '2026-01-01T00:00:00Z'): Latest => ({ tag_id: key.length, key, name: key, unit: 'W', ts, value });

describe('live data', () => {
  it('snapshot replaces, update merges and never goes back in time', () => {
    let m = applyMessage(new Map(), { type: 'snapshot', values: [row('a', 1), row('b', 2)], status: null });
    expect([...m.keys()]).toEqual(['a', 'b']);
    m = applyMessage(m, { type: 'update', values: [row('a', 5, '2026-01-01T00:00:05Z'), row('c', 3)], status: null });
    expect(m.get('a')?.value).toBe(5);
    expect(m.get('c')?.value).toBe(3);
    const same = applyMessage(m, { type: 'update', values: [row('a', 9, '2025-12-31T00:00:00Z')], status: null });
    expect(same.get('a')?.value).toBe(5);
    expect(applyMessage(m, { type: 'ping' })).toBe(m);
    const gone = applyMessage(m, { type: 'update', values: [], removed: ['c'], status: null });
    expect(gone.has('c')).toBe(false);
    expect(gridLabel(0)).toBe('Grid idle');
    expect(gridLabel(-100)).toBe('Exporting');
    m = applyMessage(m, { type: 'snapshot', values: [row('z', 1)], status: null });
    expect([...m.keys()]).toEqual(['z']);
  });

  it('backoff grows and caps', () => {
    expect(backoffMs(0, 0.5)).toBe(1000);
    expect(backoffMs(3, 0.5)).toBe(8000);
    expect(backoffMs(20, 0.5)).toBe(30000);
    expect(backoffMs(20, 1)).toBe(36000);
  });

  it('grid flow and self-sufficiency', () => {
    expect(gridFlow(new Map())).toBeUndefined();
    expect(gridFlow(new Map([['grid_export_power', row('grid_export_power', 700)]]))).toBe(-700);
    expect(gridFlow(new Map([['grid_import_power', row('grid_import_power', 300)], ['grid_export_power', row('grid_export_power', 0)]]))).toBe(300);
    expect(selfSufficiency(10, 2.5)).toBe(75);
    expect(selfSufficiency(0, 0)).toBeUndefined();
    expect(selfSufficiency(10, 12)).toBe(0);
    expect(selfSufficiency(undefined, 1)).toBeUndefined();
  });

  it('flow speed scales with power', () => {
    expect(flowDuration(0)).toBe(0);
    expect(flowDuration(100)).toBeGreaterThan(flowDuration(5000));
    expect(flowDuration(-5000)).toBe(flowDuration(5000));
    expect(flowDuration(1e9)).toBeGreaterThanOrEqual(0.35);
  });

  it('urls and midnight', () => {
    expect(wsUrl({ protocol: 'https:', host: 'x:1' })).toBe('wss://x:1/api/live/ws');
    expect(wsUrl({ protocol: 'http:', host: 'h' })).toBe('ws://h/api/live/ws');
    const m = new Date(localMidnight(new Date(2026, 5, 3, 15, 4).getTime()));
    expect([m.getDate(), m.getHours(), m.getMinutes()]).toEqual([3, 0, 0]);
  });

  it('table sorting', () => {
    const rows = [
      { ...row('b', 2, '2026-01-01T00:00:02Z'), grp: 'x' },
      { ...row('a', 3, '2026-01-01T00:00:01Z'), grp: 'y' },
    ];
    expect(sortRows(rows, 'key', true).map((r) => r.key)).toEqual(['a', 'b']);
    expect(sortRows(rows, 'value', false).map((r) => r.key)).toEqual(['a', 'b']);
    expect(sortRows(rows, 'age', true).map((r) => r.key)).toEqual(['a', 'b']);
    expect(sortRows(rows, 'grp', false).map((r) => r.key)).toEqual(['a', 'b']);
  });
});
