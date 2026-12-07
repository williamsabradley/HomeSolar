import type { WidgetDef } from '../api/types';
import {
  applyLayout,
  bottomY,
  duplicateWidget,
  gridLayout,
  moveWidget,
  readingOrder,
  newWidgetId,
  presetOf,
  rangeFromOptions,
  rangeFromQuery,
  rangeToOption,
  sameDashboard,
  stackedLayout,
  validEndpoint,
} from './DashboardUtil';

const w = (id: string, x: number, y: number, ww = 6, h = 4): WidgetDef => ({ id, type: 'line', title: id, tags: [], x, y, w: ww, h, options: {} });

describe('ranges', () => {
  it('reads saved options', () => {
    expect(rangeFromOptions({})).toEqual({ from: 'now-24h', to: 'now' });
    expect(rangeFromOptions({ range: '7d' })).toEqual({ from: 'now-7d', to: 'now' });
    expect(rangeFromOptions({ range: 'now-6h' })).toEqual({ from: 'now-6h', to: 'now' });
    expect(rangeFromOptions({ range: { from: 1000, to: 2000 } })).toEqual({ from: 1000, to: 2000 });
    expect(rangeFromOptions({ range: 'garbage' })).toEqual({ from: 'now-24h', to: 'now' });
    expect(rangeFromOptions({ range: '1.5h' })).toEqual({ from: 'now-24h', to: 'now' });
  });

  it('reads URL overrides', () => {
    expect(rangeFromQuery(new URLSearchParams('from=now-6h&to=now'))).toEqual({ from: 'now-6h', to: 'now' });
    expect(rangeFromQuery(new URLSearchParams('from=1700000000000&to=1700003600000'))).toEqual({ from: 1700000000000, to: 1700003600000 });
    expect(rangeFromQuery(new URLSearchParams('from=now-6h'))).toEqual({ from: 'now-6h', to: 'now' });
    expect(rangeFromQuery(new URLSearchParams('from=2026-01-01T00:00:00Z&to=bad'))).toEqual({ from: '2026-01-01T00:00:00Z', to: 'now' });
    expect(rangeFromQuery(new URLSearchParams('from=bogus'))).toBeUndefined();
    expect(rangeFromQuery(new URLSearchParams(''))).toBeUndefined();
    expect(validEndpoint('now-1.5h')).toBe(false);
  });

  it('round-trips presets and custom ranges to options', () => {
    expect(presetOf({ from: 'now-7d', to: 'now' })).toBe('7d');
    expect(presetOf({ from: 'now-3d', to: 'now' })).toBeUndefined();
    expect(rangeToOption({ from: 'now-90d', to: 'now' })).toBe('90d');
    expect(rangeToOption({ from: 'now-3d', to: 'now' })).toBe('3d');
    expect(rangeToOption({ from: 1, to: 2 })).toEqual({ from: 1, to: 2 });
    for (const r of [{ from: 'now-1y', to: 'now' }, { from: 5, to: 9 }]) expect(rangeFromOptions({ range: rangeToOption(r) })).toEqual(r);
  });
});

describe('layout', () => {
  const ws = [w('a', 6, 0), w('b', 0, 0), w('c', 0, 4, 12, 2)];

  it('stacks in reading order on mobile', () => {
    expect(stackedLayout(ws)).toEqual([
      { i: 'b', x: 0, y: 0, w: 1, h: 4 },
      { i: 'a', x: 0, y: 4, w: 1, h: 4 },
      { i: 'c', x: 0, y: 8, w: 1, h: 2 },
    ]);
  });

  it('caps tall widgets on mobile', () => {
    expect(stackedLayout([w('t', 0, 0, 12, 10), w('u', 0, 10, 12, 3)])).toEqual([
      { i: 't', x: 0, y: 0, w: 1, h: 6 },
      { i: 'u', x: 0, y: 6, w: 1, h: 3 },
    ]);
  });

  it('moves widgets up and down in reading order', () => {
    const order = (l: WidgetDef[]) => readingOrder(l).map((it) => it.i);
    // b a / c  →  a b / c: same-size neighbours just swap slots.
    const up = moveWidget(ws, 'a', -1);
    expect(order(up)).toEqual(['a', 'b', 'c']);
    expect(up.find((x) => x.id === 'a')).toMatchObject({ x: 0, y: 0 });
    expect(up.find((x) => x.id === 'b')).toMatchObject({ x: 6, y: 0 });
    expect(up.find((x) => x.id === 'c')).toBe(ws[2]);
    // a (half) below → c (full) above it.
    expect(order(moveWidget(ws, 'c', -1))).toEqual(['b', 'c', 'a']);
    expect(order(moveWidget(ws, 'b', 1))).toEqual(['a', 'b', 'c']);
    // Ends are no-ops.
    expect(moveWidget(ws, 'b', -1)).toBe(ws);
    expect(moveWidget(ws, 'c', 1)).toBe(ws);
    expect(moveWidget(ws, 'zz', 1)).toBe(ws);
  });

  it('keeps the new order when sizes differ', () => {
    // c(half) b(half) / a(full): moving a up one place must give c a b.
    const l = [w('c', 0, 0), w('b', 6, 0), w('a', 0, 4, 12, 3)];
    const out = moveWidget(l, 'a', -1);
    expect(readingOrder(out).map((it) => it.i)).toEqual(['c', 'a', 'b']);
    // No overlaps in the stored desktop layout.
    const g = gridLayout(out);
    for (const p of g) for (const q of g) if (p !== q) expect(p.x < q.x + q.w && q.x < p.x + p.w && p.y < q.y + q.h && q.y < p.y + p.h).toBe(false);
  });

  it('clamps stored positions to the grid', () => {
    expect(gridLayout([w('x', 10, -1, 20, 0)])).toEqual([{ i: 'x', x: 0, y: 0, w: 12, h: 1 }]);
    expect(gridLayout([w('x', 10, 0, 4, 2)])).toEqual([{ i: 'x', x: 8, y: 0, w: 4, h: 2 }]);
  });

  it('applies layout changes and keeps identity when nothing moved', () => {
    expect(applyLayout(ws, gridLayout(ws))).toBe(ws);
    const moved = applyLayout(ws, [{ i: 'a', x: 0, y: 6, w: 4, h: 3 }]);
    expect(moved[0]).toMatchObject({ id: 'a', x: 0, y: 6, w: 4, h: 3 });
    expect(moved[1]).toBe(ws[1]);
  });

  it('places new and duplicated widgets', () => {
    expect(bottomY(ws)).toBe(6);
    expect(bottomY([])).toBe(0);
    const id = newWidgetId(ws);
    expect(ws.some((x) => x.id === id)).toBe(false);
    const src = { ...ws[0], options: { colors: { pv: '#fff' } } };
    const d = duplicateWidget(ws, src);
    expect(d.id).not.toBe(src.id);
    expect(d.title).toBe('a (copy)');
    expect(d.y).toBe(4);
    expect(d.options).toEqual(src.options);
    expect(d.options).not.toBe(src.options);
  });

  it('detects unsaved changes', () => {
    const a = { title: 't', widgets: ws, options: { range: '24h' } };
    expect(sameDashboard(a, { ...a, widgets: [...ws] })).toBe(true);
    expect(sameDashboard(a, { ...a, title: 'u' })).toBe(false);
    expect(sameDashboard(a, { ...a, widgets: applyLayout(ws, [{ i: 'a', x: 0, y: 9, w: 6, h: 4 }]) })).toBe(false);
    expect(sameDashboard(a, { ...a, options: { range: '7d' } })).toBe(false);
  });
});
