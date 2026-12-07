// Energy reports (unit 5): API types, calls and pure date helpers. Dates are local calendar
// dates as 'YYYY-MM-DD' strings; arithmetic is done on UTC dates so the browser zone never
// shifts a day.
import { get, qs } from '../api/client';

export type Period = 'day' | 'week' | 'month' | 'year';

export const ENERGY_FIELDS = ['generation', 'consumption', 'import', 'export', 'charge', 'discharge', 'pv1', 'pv2'] as const;
export type EnergyField = (typeof ENERGY_FIELDS)[number];

export type EnergyFields = Record<EnergyField, number | null> & {
  self_consumption_kwh: number | null;
  self_consumption_pct: number | null;
  self_sufficiency_pct: number | null;
  peak_power_w: number | null;
};

export interface EnergyRow extends EnergyFields {
  /** Local date the period starts on. */
  date: string;
  start: string;
  end: string;
}

export interface EnergyReport {
  period: Period;
  tz: string;
  rows: EnergyRow[];
  totals: EnergyRow;
}

export interface EnergySummary {
  tz: string;
  today: EnergyRow;
  yesterday: EnergyRow;
  week: EnergyRow;
  month: EnergyRow;
  year: EnergyRow;
  lifetime: EnergyFields;
}

export interface RangeQuery {
  period: Period;
  from?: string;
  to?: string;
}

export const reportsApi = {
  energy: (q: RangeQuery, signal?: AbortSignal) => get<EnergyReport>(`/energy${qs({ ...q })}`, signal),
  summary: () => get<EnergySummary>('/energy/summary'),
  csvUrl: (q: RangeQuery) => `/api/energy/csv${qs({ ...q })}`,
};

// ---- date helpers ----

const parse = (d: string) => {
  const [y, m, day] = d.split('-').map(Number);
  return new Date(Date.UTC(y, m - 1, day));
};
const fmt = (d: Date) => d.toISOString().slice(0, 10);

export function addDays(d: string, n: number): string {
  const x = parse(d);
  x.setUTCDate(x.getUTCDate() + n);
  return fmt(x);
}

export function addMonths(d: string, n: number): string {
  const x = parse(d);
  const day = x.getUTCDate();
  x.setUTCDate(1);
  x.setUTCMonth(x.getUTCMonth() + n);
  const last = new Date(Date.UTC(x.getUTCFullYear(), x.getUTCMonth() + 1, 0)).getUTCDate();
  x.setUTCDate(Math.min(day, last));
  return fmt(x);
}

/** Today's local date in the browser (assumed to match the server's zone). */
export function todayLocal(now: Date = new Date()): string {
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, '0');
  const d = String(now.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

/** First date of the period containing `d` (weeks start Monday). */
export function periodStart(p: Period, d: string): string {
  const x = parse(d);
  switch (p) {
    case 'day':
      return d;
    case 'week':
      return addDays(d, -((x.getUTCDay() + 6) % 7));
    case 'month':
      return d.slice(0, 8) + '01';
    case 'year':
      return d.slice(0, 5) + '01-01';
  }
}

/** Start of the period `n` periods after the one starting at `start`. */
export function shiftPeriod(p: Period, start: string, n: number): string {
  switch (p) {
    case 'day':
      return addDays(start, n);
    case 'week':
      return addDays(start, 7 * n);
    case 'month':
      return addMonths(start, n);
    case 'year':
      return addMonths(start, 12 * n);
  }
}

/** Number of periods touched by [from, to]. */
export function periodCount(p: Period, from: string, to: string): number {
  let s = periodStart(p, from);
  let n = 0;
  while (s <= to && n < 100000) {
    n++;
    s = shiftPeriod(p, s, 1);
  }
  return n;
}

/** The same number of periods immediately before [from, to] (for compare mode). */
export function previousRange(p: Period, from: string, to: string): { from: string; to: string } {
  const s = periodStart(p, from);
  const n = periodCount(p, from, to);
  return { from: shiftPeriod(p, s, -n), to: addDays(s, -1) };
}

export interface Preset {
  label: string;
  period: Period;
  from: string;
  to: string;
}

export function presets(today: string): Preset[] {
  const month = periodStart('month', today);
  const year = periodStart('year', today);
  return [
    { label: 'Last 7 days', period: 'day', from: addDays(today, -6), to: today },
    { label: 'Last 31 days', period: 'day', from: addDays(today, -30), to: today },
    { label: 'This month', period: 'day', from: month, to: today },
    { label: 'Last month', period: 'day', from: addMonths(month, -1), to: addDays(month, -1) },
    { label: 'Last 12 weeks', period: 'week', from: addDays(periodStart('week', today), -77), to: today },
    { label: 'Last 12 months', period: 'month', from: addMonths(month, -11), to: today },
    { label: 'This year', period: 'month', from: year, to: today },
    { label: 'Last year', period: 'month', from: addMonths(year, -12), to: addDays(year, -1) },
    { label: 'All years', period: 'year', from: '', to: '' },
  ];
}

/** Default range for a period (matches the server defaults; '' = all for years). */
export function defaultRange(p: Period, today: string): { from: string; to: string } {
  switch (p) {
    case 'day':
      return { from: addDays(today, -30), to: today };
    case 'week':
      return { from: addDays(periodStart('week', today), -77), to: today };
    case 'month':
      return { from: addMonths(periodStart('month', today), -11), to: today };
    case 'year':
      return { from: '', to: '' };
  }
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const DOW = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

/** Axis/table label for a period starting on `date`. */
export function periodLabel(p: Period, date: string): string {
  const x = parse(date);
  const mon = MONTHS[x.getUTCMonth()];
  switch (p) {
    case 'day':
      return `${DOW[x.getUTCDay()]} ${x.getUTCDate()} ${mon}`;
    case 'week':
      return `Wk ${x.getUTCDate()} ${mon}`;
    case 'month':
      return `${mon} ${x.getUTCFullYear()}`;
    case 'year':
      return String(x.getUTCFullYear());
  }
}

export function fmtKwh(v: number | null | undefined, digits = 1): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '–';
  return Math.abs(v) >= 1000 ? `${(v / 1000).toFixed(2)} MWh` : `${v.toFixed(digits)} kWh`;
}

export function fmtPct(v: number | null | undefined): string {
  return v === null || v === undefined ? '–' : `${v.toFixed(0)}%`;
}
