// Pure series-manipulation helpers (unit-tested).
import type { Series, SeriesPoint } from '../../api/types';

export interface TimeWindow {
  from: number;
  to: number;
}

/**
 * Line-chart zoom: keep the overview points outside the zoom window and replace the points inside it
 * with the finer detail fetch, per tag key.
 */
export function mergeDetail(overview: Series[], detail: Series[] | undefined, win: TimeWindow | null): Series[] {
  if (!detail || !win) return overview;
  const byKey = new Map(detail.map((s) => [s.key, s]));
  return overview.map((s) => {
    const d = byKey.get(s.key);
    if (!d) return s;
    const before = s.points.filter((p) => p[0] < win.from);
    const after = s.points.filter((p) => p[0] > win.to);
    return { ...s, points: [...before, ...d.points.filter((p) => p[0] >= win.from && p[0] <= win.to), ...after] };
  });
}

/** Join two series on identical bucket timestamps: [x.avg, y.avg, ts] for each common bucket. */
export function joinSeries(x: SeriesPoint[], y: SeriesPoint[]): [number, number, number][] {
  const ys = new Map<number, number>();
  for (const p of y) if (Number.isFinite(p[1])) ys.set(p[0], p[1]);
  const out: [number, number, number][] = [];
  for (const p of x) {
    const v = ys.get(p[0]);
    if (v !== undefined && Number.isFinite(p[1])) out.push([p[1], v, p[0]]);
  }
  return out;
}
