// Forecasting (unit 13): API types, calls and pure helpers for the /forecast page.
import { get, qs } from '../api/client';

export type ForecastMethod = 'yesterday' | 'week' | 'month' | 'weekday' | 'blend';

export const METHODS: { id: ForecastMethod; label: string; needs: string }[] = [
  { id: 'yesterday', label: 'Yesterday', needs: "yesterday's data (1 day)" },
  { id: 'week', label: 'Last week avg', needs: 'at least 1 of the last 7 days (best with all 7)' },
  { id: 'month', label: 'Last month avg', needs: 'at least 1 of the last 30 days (best with 30)' },
  { id: 'weekday', label: 'Same weekday', needs: 'the same weekday 1–4 weeks ago (at least 7 days of history)' },
  { id: 'blend', label: 'Blend', needs: 'at least 1 previous day (best with 30): 0.5·week + 0.3·yesterday + 0.2·month' },
];

export const methodLabel = (m: ForecastMethod) => METHODS.find((x) => x.id === m)?.label ?? m;

export const BUCKETS = [5, 15, 30, 60] as const;

export interface ForecastPoint {
  /** Epoch ms of the local bucket start. */
  t: number;
  predicted: number | null;
  low: number | null;
  high: number | null;
  actual: number | null;
}

export interface ForecastProfile {
  tag: string;
  name: string;
  unit: string;
  method: ForecastMethod;
  date: string;
  tz: string;
  bucket_min: number;
  days_used: number;
  dates_used: string[];
  window_days: number;
  points: ForecastPoint[];
  predicted_kwh: number | null;
  actual_kwh_so_far: number | null;
  remaining_predicted_kwh: number | null;
}

export type DailyField = 'generation' | 'consumption' | 'import' | 'export';

export interface DailyForecast {
  field: DailyField;
  method: ForecastMethod;
  tz: string;
  days_used: number;
  window_days: number;
  days: { date: string; predicted: number | null; low: number | null; high: number | null; actual: number | null }[];
}

export interface MethodScore {
  method: ForecastMethod;
  days_evaluated: number;
  mae: number | null;
  bias: number | null;
  mape_pct: number | null;
  daily: { date: string; predicted: number; actual: number }[];
  best: boolean;
}

export interface Accuracy {
  tag: string;
  unit: string;
  tz: string;
  bucket_min: number;
  days: number;
  total_unit: string;
  best: ForecastMethod | null;
  methods: MethodScore[];
}

export interface ProfileQuery {
  tag: string;
  method: ForecastMethod;
  date: string;
  bucket: number;
}

export const forecastApi = {
  profile: (q: ProfileQuery, signal?: AbortSignal) => get<ForecastProfile>(`/forecast/profile${qs({ ...q })}`, signal),
  daily: (field: DailyField, method: ForecastMethod, days = 7) =>
    get<DailyForecast>(`/forecast/daily${qs({ field, method, days })}`),
  accuracy: (tag: string, days = 14, bucket = 15) => get<Accuracy>(`/forecast/accuracy${qs({ tag, days, bucket })}`),
};

// ---- tag presets ----

export interface Preset {
  id: string;
  label: string;
  tag: string;
  /** Noun used in titles and legends ("generation" → "Actual generation"). */
  noun: string;
}

export const PRESETS: Preset[] = [
  { id: 'pv', label: 'Solar generation (DC)', tag: 'pv_power', noun: 'generation' },
  { id: 'ac', label: 'Solar generation (AC)', tag: 'ac_power', noun: 'generation' },
  { id: 'load', label: 'House consumption', tag: 'load_power', noun: 'consumption' },
  { id: 'export', label: 'Grid export', tag: 'grid_export_power', noun: 'export' },
  { id: 'import', label: 'Grid import', tag: 'grid_import_power', noun: 'import' },
];

/** Card title and legend labels for a tag. */
export function labelsFor(tag: string, tagName?: string) {
  const p = PRESETS.find((x) => x.tag === tag);
  if (p) {
    const title =
      p.noun === 'generation' ? 'Solar generation forecast' : p.noun === 'consumption' ? 'House consumption forecast' : `Grid ${p.noun} forecast`;
    return { title, actual: `Actual ${p.noun}`, predicted: `Predicted ${p.noun}` };
  }
  const name = tagName || tag;
  return { title: `${name} forecast`, actual: `Actual ${name}`, predicted: `Predicted ${name}` };
}

/** PV tags get an x-axis limited to daylight. */
export function isSolarTag(tag: string): boolean {
  return /^(pv|solar|ac_power)/.test(tag.toLowerCase());
}

/**
 * Daylight window for a PV chart: from the first to the end of the last bucket whose predicted
 * (or actual) value exceeds `threshold` of the peak, padded by `padBuckets`. Null when there is
 * nothing above the threshold (show the whole day).
 */
export function daylightWindow(
  points: ForecastPoint[],
  bucketMin: number,
  threshold = 0.01,
  padBuckets = 2,
): [number, number] | null {
  const v = (p: ForecastPoint) => Math.max(p.predicted ?? 0, p.actual ?? 0);
  const peak = Math.max(0, ...points.map(v));
  if (peak <= 0 || points.length === 0) return null;
  let first = -1;
  let last = -1;
  points.forEach((p, i) => {
    if (v(p) > peak * threshold) {
      if (first < 0) first = i;
      last = i;
    }
  });
  if (first < 0) return null;
  const step = bucketMin * 60_000;
  const lo = Math.max(points[0].t, points[first].t - padBuckets * step);
  const dayEnd = points[points.length - 1].t + step;
  const hi = Math.min(dayEnd, points[last].t + step + padBuckets * step);
  return [lo, hi];
}

/** Display scaling: W are shown as kW (like the reference chart); other units unchanged. */
export function displayUnit(unit: string): { unit: string; div: number } {
  return unit === 'W' ? { unit: 'kW', div: 1000 } : { unit, div: 1 };
}

/** Whether a profile has enough history for a prediction. */
export const hasPrediction = (p?: ForecastProfile) => !!p && p.days_used > 0 && p.points.some((x) => x.predicted !== null);

/** 'today' | 'tomorrow' | 'YYYY-MM-DD' → a label. */
export function targetLabel(date: string, today: string, tomorrow: string): string {
  if (date === today) return 'Today';
  if (date === tomorrow) return 'Tomorrow';
  return date;
}
