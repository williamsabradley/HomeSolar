// Time bucketing and energy computations (pure, unit-tested).
//
// Series points are [ts_ms, avg, min, max]. For tags of kind counter/daily/state the server puts the
// bucket's LAST value in the avg slot (see API.md, unit 3), which is what the delta logic relies on.
//
// Per-bucket values (bar / heatmap widgets), by tag kind:
//  - gauge:   mean of the point averages that fall into the bucket.
//  - state:   last value in the bucket.
//  - counter: energy per period = last(bucket) - last(previous non-empty bucket). For the first bucket
//             (no predecessor) the bucket's own first value (its min) is used as the baseline. A negative
//             delta means the counter was reset, so the bucket falls back to last - min within itself.
//  - daily:   a counter that resets at local midnight (e.g. gen_today).
//             * bucket >= day: each local day contributes its maximum (= end-of-day value); week/month
//               buckets sum their days.
//             * hour buckets: last - last(previous bucket) when the previous bucket is the same local
//               day, else last - 0 (the counter restarted at midnight). Negative deltas clamp as above.
//
// Buckets are formed in the BROWSER's local time zone. The server aligns day buckets to its TZ, so
// the browser and the server are assumed to share a time zone (the normal single-household setup);
// otherwise day/week/month bars shift by the zone difference.

import type { SeriesPoint, Tag } from '../../api/types';

export type BucketSize = 'hour' | 'day' | 'week' | 'month';
export type TagKind = Tag['kind'];

const HOUR = 3_600_000;
const DAY = 86_400_000;

/** Local-time start of the bucket containing `ms`. Weeks start on Monday. */
export function bucketStart(ms: number, size: BucketSize): number {
  const d = new Date(ms);
  switch (size) {
    case 'hour':
      d.setMinutes(0, 0, 0);
      break;
    case 'day':
      d.setHours(0, 0, 0, 0);
      break;
    case 'week': {
      d.setHours(0, 0, 0, 0);
      const dow = (d.getDay() + 6) % 7; // Monday = 0
      d.setDate(d.getDate() - dow);
      break;
    }
    case 'month':
      d.setHours(0, 0, 0, 0);
      d.setDate(1);
      break;
  }
  return d.getTime();
}

/** Start of the bucket after the one starting at `start`. */
export function nextBucket(start: number, size: BucketSize): number {
  const d = new Date(start);
  switch (size) {
    case 'hour':
      return start + HOUR;
    case 'day':
      d.setDate(d.getDate() + 1);
      break;
    case 'week':
      d.setDate(d.getDate() + 7);
      break;
    case 'month':
      d.setMonth(d.getMonth() + 1);
      break;
  }
  return d.getTime();
}

/** Automatic bucket size for a span: ≤2 days → hour, ≤62 days → day, ≤200 days → week, else month. */
export function autoBucket(spanMs: number): BucketSize {
  if (spanMs <= 2 * DAY) return 'hour';
  if (spanMs <= 62 * DAY) return 'day';
  if (spanMs <= 200 * DAY) return 'week';
  return 'month';
}

/** Points to request from /api/series so the server returns buckets no coarser than `size`. */
export function pointsForBucket(spanMs: number, size: BucketSize): number {
  const unit = size === 'hour' ? HOUR : DAY;
  return Math.ceil(spanMs / unit);
}

export interface BucketValue {
  start: number;
  value: number;
}

/** True when a kind is treated as an accumulating energy counter. */
export function isEnergyKind(kind: TagKind | undefined): boolean {
  return kind === 'counter' || kind === 'daily';
}

function groupBy(points: SeriesPoint[], size: BucketSize): Map<number, SeriesPoint[]> {
  const out = new Map<number, SeriesPoint[]>();
  const sorted = [...points].sort((a, b) => a[0] - b[0]);
  for (const p of sorted) {
    if (!Number.isFinite(p[1])) continue;
    const k = bucketStart(p[0], size);
    const arr = out.get(k);
    if (arr) arr.push(p);
    else out.set(k, [p]);
  }
  return out;
}

const minOf = (ps: SeriesPoint[]) => Math.min(...ps.map((p) => (Number.isFinite(p[2]) ? p[2] : p[1])));
const maxOf = (ps: SeriesPoint[]) => Math.max(...ps.map((p) => (Number.isFinite(p[3]) ? p[3] : p[1])));
const lastOf = (ps: SeriesPoint[]) => ps[ps.length - 1][1];

/** Per-local-day maximum (end-of-day value) of a daily-reset counter. */
export function dailyMaxima(points: SeriesPoint[]): BucketValue[] {
  return [...groupBy(points, 'day')].map(([start, ps]) => ({ start, value: maxOf(ps) }));
}

/** Aggregate points into local-time buckets according to the tag kind (see header comment). */
export function aggregateBuckets(points: SeriesPoint[], kind: TagKind | undefined, size: BucketSize): BucketValue[] {
  if (kind === 'daily' && size !== 'hour') {
    const sums = new Map<number, number>();
    for (const d of dailyMaxima(points)) {
      const k = bucketStart(d.start, size);
      sums.set(k, (sums.get(k) ?? 0) + d.value);
    }
    return [...sums].map(([start, value]) => ({ start, value }));
  }
  const groups = groupBy(points, size);
  const out: BucketValue[] = [];
  let prevLast: number | undefined;
  let prevStart: number | undefined;
  for (const [start, ps] of groups) {
    const last = lastOf(ps);
    let value: number;
    if (kind === 'counter' || kind === 'daily') {
      let base: number;
      if (kind === 'daily') {
        const sameDay = prevStart !== undefined && bucketStart(prevStart, 'day') === bucketStart(start, 'day');
        base = sameDay ? (prevLast as number) : prevStart === undefined ? minOf(ps) : 0;
      } else {
        base = prevLast ?? minOf(ps);
      }
      value = last - base;
      if (value < 0) value = Math.max(0, last - minOf(ps));
    } else if (kind === 'state') {
      value = last;
    } else {
      value = ps.reduce((s, p) => s + p[1], 0) / ps.length;
    }
    out.push({ start, value });
    prevLast = last;
    prevStart = start;
  }
  return out;
}

/** Factor to convert a power unit to kW (undefined when not a power unit). */
export function powerToKW(unit: string): number | undefined {
  switch (unit) {
    case 'W':
    case 'VA':
      return 1 / 1000;
    case 'kW':
    case 'kVA':
      return 1;
    case 'MW':
      return 1000;
    default:
      return undefined;
  }
}

/** Factor to convert an energy unit to kWh (undefined when not an energy unit). */
export function energyToKWh(unit: string): number | undefined {
  switch (unit) {
    case 'Wh':
      return 1 / 1000;
    case 'kWh':
      return 1;
    case 'MWh':
      return 1000;
    default:
      return undefined;
  }
}

/**
 * Energy (kWh) represented by a series over its whole range, or undefined when the tag is neither an
 * energy counter nor a power gauge.
 *  - counter: sum of positive increments of the last values (resets are skipped), including the
 *             first bucket's own increase (last - min).
 *  - daily:   sum over local days of the end-of-day maximum, minus the value at the start of the range
 *             (the first point's min), which belongs to before the range.
 *  - power gauge (W/kW/VA): Σ avg × bucket width (buckets with no data count as zero).
 */
export function energyOverRange(points: SeriesPoint[], kind: TagKind | undefined, unit: string, bucketS: number): number | undefined {
  const ps = points.filter((p) => Number.isFinite(p[1])).sort((a, b) => a[0] - b[0]);
  if (kind === 'counter' || kind === 'daily') {
    const f = energyToKWh(unit) ?? 1;
    if (ps.length === 0) return 0;
    if (kind === 'counter') {
      let total = Math.max(0, ps[0][1] - (Number.isFinite(ps[0][2]) ? ps[0][2] : ps[0][1]));
      for (let i = 1; i < ps.length; i++) total += Math.max(0, ps[i][1] - ps[i - 1][1]);
      return total * f;
    }
    const days = dailyMaxima(ps);
    const total = days.reduce((s, d) => s + d.value, 0) - (Number.isFinite(ps[0][2]) ? ps[0][2] : 0);
    return Math.max(0, total) * f;
  }
  const kw = powerToKW(unit);
  if (kw === undefined) return undefined;
  const hours = bucketS > 0 ? bucketS / 3600 : 0;
  if (hours === 0) {
    // Raw samples: trapezoid-free left Riemann sum over the actual gaps.
    let total = 0;
    for (let i = 1; i < ps.length; i++) total += ps[i - 1][1] * ((ps[i][0] - ps[i - 1][0]) / HOUR);
    return total * kw;
  }
  return ps.reduce((s, p) => s + p[1] * hours, 0) * kw;
}

/** Weighted summary of a series: min of mins, mean of avgs, max of maxes, last avg. */
export function seriesStats(points: SeriesPoint[]): { min: number; avg: number; max: number; last: number } | undefined {
  const ps = points.filter((p) => Number.isFinite(p[1]));
  if (ps.length === 0) return undefined;
  let min = Infinity;
  let max = -Infinity;
  let sum = 0;
  for (const p of ps) {
    min = Math.min(min, Number.isFinite(p[2]) ? p[2] : p[1]);
    max = Math.max(max, Number.isFinite(p[3]) ? p[3] : p[1]);
    sum += p[1];
  }
  return { min, avg: sum / ps.length, max, last: ps[ps.length - 1][1] };
}
