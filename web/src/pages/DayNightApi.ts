// Day vs night energy (unit 14) API calls, types and pure helpers, kept local to the page.
import { get, put, qs } from '../api/client';

export type DnPeriod = 'day' | 'week' | 'month';

export interface DnStats {
  day_load: number;
  night_load: number;
  total_load: number;
  solar_to_home: number;
  day_shortfall: number;
  night_shortfall: number;
  export: number;
  night_covered_by_export_pct: number | null;
  solar_fraction_pct: number | null;
  day_hours: number;
  night_hours: number;
  avg_night_w: number | null;
  peak_night_w: number | null;
  base_load_w: number | null;
}

export interface DnRow extends DnStats {
  /** Epoch ms of the local period start / end. */
  start: number;
  end: number;
  label: string;
}

export interface DnReport {
  period: DnPeriod;
  from: number;
  to: number;
  tz: string;
  tier: string;
  bucket_s: number;
  pv_threshold_w: number;
  rows: DnRow[];
  totals: DnStats;
}

export interface DnSlot {
  minute: number;
  label: string;
  load_w: number | null;
  solar_w: number | null;
  import_w: number | null;
  export_w: number | null;
  day_fraction: number | null;
  hours: number;
}

export interface DnProfile {
  from: number;
  to: number;
  tz: string;
  tier: string;
  bucket: number;
  pv_threshold_w: number;
  days: number;
  slots: DnSlot[];
}

export interface DnHeatmap {
  from: number;
  to: number;
  tz: string;
  tier: string;
  pv_threshold_w: number;
  dates: string[];
  /** [date_index, hour, load_w, import_w, solar_w] */
  cells: [number, number, number, number, number][];
  max_load_w: number | null;
}

export interface DnSettings {
  pv_threshold_w: number;
}

export interface DnRange {
  from: number;
  to: string | number;
}

export const dayNightApi = {
  report: (period: DnPeriod, r: DnRange) => get<DnReport>(`/daynight${qs({ period, from: r.from, to: r.to })}`),
  profile: (r: DnRange, bucket: 15 | 30 | 60) => get<DnProfile>(`/daynight/profile${qs({ from: r.from, to: r.to, bucket })}`),
  heatmap: (r: DnRange) => get<DnHeatmap>(`/daynight/heatmap${qs({ from: r.from, to: r.to })}`),
  csvUrl: (period: DnPeriod, r: DnRange) => `/api/daynight/csv${qs({ period, from: r.from, to: r.to })}`,
  settings: () => get<DnSettings>('/daynight/settings'),
  saveSettings: (s: DnSettings) => put<DnSettings>('/daynight/settings', s),
};

export type PresetId = '7d' | '30d' | '90d' | '12m' | 'this_month' | 'last_month' | 'custom';

export const PRESETS: { id: PresetId; label: string }[] = [
  { id: '7d', label: 'Last 7 days' },
  { id: '30d', label: 'Last 30 days' },
  { id: '90d', label: 'Last 90 days' },
  { id: '12m', label: 'Last 12 months' },
  { id: 'this_month', label: 'This month' },
  { id: 'last_month', label: 'Last month' },
  { id: 'custom', label: 'Custom' },
];

const midnight = (y: number, m: number, d: number) => new Date(y, m, d).getTime();

/** Resolve a preset to a range in browser-local calendar days (assumed to match the server TZ). */
export function presetRange(id: PresetId, now: Date, custom?: { from: string; to: string }): DnRange {
  const y = now.getFullYear();
  const m = now.getMonth();
  const d = now.getDate();
  switch (id) {
    case '7d':
      return { from: midnight(y, m, d - 6), to: 'now' };
    case '30d':
      return { from: midnight(y, m, d - 29), to: 'now' };
    case '90d':
      return { from: midnight(y, m, d - 89), to: 'now' };
    case '12m':
      return { from: midnight(y, m - 11, 1), to: 'now' };
    case 'this_month':
      return { from: midnight(y, m, 1), to: 'now' };
    case 'last_month':
      return { from: midnight(y, m - 1, 1), to: midnight(y, m, 1) };
    case 'custom': {
      const f = parseDate(custom?.from) ?? midnight(y, m, d - 29);
      // The "to" date is inclusive: end at the following midnight.
      const t = parseDate(custom?.to, true);
      return { from: f, to: t !== undefined && t < now.getTime() ? t : 'now' };
    }
  }
}

/** `YYYY-MM-DD` → local midnight epoch ms of the *next* day when `endOfDay`, else of that day. */
export function parseDate(s: string | undefined, endOfDay = false): number | undefined {
  if (!s) return undefined;
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(s);
  if (!m) return undefined;
  return midnight(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + (endOfDay ? 1 : 0));
}

/** Profile/heatmap endpoints accept at most 366 days: clamp the start. */
export function clampForProfile(r: DnRange, now: number): DnRange {
  const to = typeof r.to === 'number' ? r.to : now;
  const min = to - 366 * 86_400_000 + 60_000;
  return { from: Math.max(r.from, min), to: r.to };
}

/** Trailing moving average over a calendar window of `days` (rows sorted by start). Rows with
 * null values are skipped; the result is null until there is at least one value in the window. */
export function movingAverage(points: { start: number; value: number | null }[], days: number): (number | null)[] {
  const win = days * 86_400_000;
  return points.map((p, i) => {
    let sum = 0;
    let n = 0;
    for (let j = i; j >= 0 && points[j].start > p.start - win; j--) {
      const v = points[j].value;
      if (v !== null && Number.isFinite(v)) {
        sum += v;
        n++;
      }
    }
    return n ? sum / n : null;
  });
}

/** Contiguous slot runs classified as night (day_fraction < 0.5 or no data), as [first, last] indices. */
export function nightRuns(slots: DnSlot[]): [number, number][] {
  const runs: [number, number][] = [];
  let start = -1;
  slots.forEach((s, i) => {
    const night = s.day_fraction === null || s.day_fraction < 0.5;
    if (night && start < 0) start = i;
    if (!night && start >= 0) {
      runs.push([start, i - 1]);
      start = -1;
    }
  });
  if (start >= 0) runs.push([start, slots.length - 1]);
  return runs;
}

export const fmtNum = (v: number | null | undefined, d = 1) =>
  v === null || v === undefined || !Number.isFinite(v) ? '–' : v.toFixed(d);
