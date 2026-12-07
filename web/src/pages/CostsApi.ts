// Costs & savings (unit 15) API calls, types and pure helpers, kept local to the cost pages.
import { get, put, qs } from '../api/client';

export interface ImportPeriod {
  name: string;
  c_per_kwh: number;
  /** 0 = Monday … 6 = Sunday */
  days: number[];
  start: string;
  end: string;
}

export interface ExportPeriod {
  name: string;
  c_per_kwh: number;
  start: string;
  end: string;
}

export interface Tariff {
  plan_name: string;
  currency: string;
  gst_included: boolean;
  supply_c_per_day: number;
  import_periods: ImportPeriod[];
  export_periods: ExportPeriod[];
  export_daily_cap_kwh: number | null;
  effective_from: string;
  note: string;
}

export interface Preset {
  id: string;
  name: string;
  description: string;
  applies: 'all' | 'import' | 'export';
  placeholder: boolean;
  tariff: Tariff;
}

export interface Amounts {
  import_kwh: number;
  export_kwh: number;
  load_kwh: number;
  solar_to_home_kwh: number;
  import_cost: number;
  supply_cost: number;
  export_credit: number;
  net_cost: number;
  without_solar_cost: number;
  savings: number;
  avoided_import: number;
  export_peak_kwh: number;
  export_offpeak_kwh: number;
  days: number;
}

export interface CostRow extends Amounts {
  start: string;
  end: string;
  label: string;
}

export interface Insight {
  peak_export_share_pct: number | null;
  self_consumption_value_per_kwh: number;
  export_value_per_kwh: number | null;
  export_rate_min_per_kwh: number | null;
  export_rate_max_per_kwh: number | null;
}

export interface CostsResponse {
  period: Period;
  plan_name: string;
  currency: string;
  note: string;
  rows: CostRow[];
  totals: Amounts;
  insight: Insight;
}

export interface Band {
  net_cost_low: number;
  net_cost_high: number;
  savings_low: number;
  savings_high: number;
}

export interface DayForecast extends Amounts {
  date: string;
  band: Band | null;
}

export interface ForecastResponse {
  method: Method;
  plan_name: string;
  note: string;
  days_used: number;
  components: { yesterday: number; week: number; month: number };
  today: { date: string; actual: Amounts; projected: Amounts | null; band: Band | null };
  days: DayForecast[];
  projected_month: (Amounts & { month: string; days_actual: number; days_predicted: number }) | null;
  projected_quarter_bill: number | null;
  projected_annual_savings: number | null;
  insight: Insight;
  message: string | null;
}

export interface PlanResult extends Amounts {
  id: string;
  name: string;
  current: boolean;
  annual_net_cost: number | null;
  annual_savings: number | null;
  annual_diff_vs_current: number | null;
  cheapest: boolean;
  requires_advanced_meter: boolean;
}

export interface CompareResponse {
  from: string;
  to: string;
  days_used: number;
  low_confidence: boolean;
  note: string;
  plans: PlanResult[];
}

export type Period = 'day' | 'week' | 'month' | 'year';
export type Method = 'yesterday' | 'week' | 'month' | 'blend';

export const costsApi = {
  tariff: () => get<Tariff>('/costs/tariff'),
  saveTariff: (t: Tariff) => put<Tariff>('/costs/tariff', t),
  presets: () => get<Preset[]>('/costs/presets'),
  costs: (period: Period, from?: string, to?: string) => get<CostsResponse>(`/costs${qs({ period, from, to })}`),
  csvUrl: (period: Period, from?: string, to?: string) => `/api/costs/csv${qs({ period, from, to })}`,
  forecast: (method: Method, days = 7) => get<ForecastResponse>(`/costs/forecast${qs({ method, days })}`),
  compare: (from?: string, to?: string) => get<CompareResponse>(`/costs/compare${qs({ from, to })}`),
};

/** "$1,234.56"; negative as "−$1.23". */
export function money(v: number | null | undefined, decimals = 2): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '–';
  const s = Math.abs(v).toLocaleString('en-AU', { minimumFractionDigits: decimals, maximumFractionDigits: decimals });
  return `${v < 0 ? '−' : ''}$${s}`;
}

/** Cents per kWh from $/kWh: 0.3326 → "33.3c". */
export function centsPerKwh(dollars: number | null | undefined): string {
  if (dollars === null || dollars === undefined) return '–';
  return `${(dollars * 100).toFixed(1).replace(/\.0$/, '')}c`;
}

/** Apply a preset to a tariff according to its `applies` scope. */
export function applyPreset(current: Tariff, p: Preset): Tariff {
  const t = structuredClone(p.tariff);
  if (p.applies === 'all') return t;
  if (p.applies === 'import') {
    return {
      ...current,
      plan_name: t.plan_name,
      supply_c_per_day: t.supply_c_per_day,
      import_periods: t.import_periods,
      gst_included: t.gst_included,
      effective_from: t.effective_from,
      note: t.note,
    };
  }
  return { ...current, export_periods: t.export_periods, export_daily_cap_kwh: t.export_daily_cap_kwh };
}

const toMin = (s: string): number | null => {
  const m = /^(\d{1,2}):(\d{2})$/.exec(s.trim());
  if (!m) return null;
  const v = Number(m[1]) * 60 + Number(m[2]);
  return Number(m[2]) < 60 && v <= 1440 ? v : null;
};

function inWindow(m: number, start: number, end: number): boolean {
  const s = start % 1440;
  const e = end % 1440;
  if (s === e) return true;
  return s < e ? m >= s && m < e : m >= s || m < e;
}

const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
export const DAY_NAMES = DAYS;

/** Client-side mirror of the server's coverage check, for live feedback while editing. */
export function importGaps(periods: ImportPeriod[]): string[] {
  const parsed = periods.map((p) => ({ s: toMin(p.start), e: toMin(p.end), days: p.days }));
  const covered = (d: number, m: number) =>
    parsed.some((p) => p.s !== null && p.e !== null && p.days.includes(d) && inWindow(m, p.s, p.e));
  const out: string[] = [];
  const hhmm = (m: number) => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
  for (let d = 0; d < 7; d++) {
    let m = 0;
    while (m < 1440) {
      if (covered(d, m)) {
        m++;
        continue;
      }
      const s = m;
      while (m < 1440 && !covered(d, m)) m++;
      out.push(`${DAYS[d]} ${hhmm(s)}–${hhmm(m)}`);
    }
  }
  return out;
}

/** Compact day list: [0..6] → "Every day", [0..4] → "Mon–Fri", else "Mon, Wed". */
export function daysLabel(days: number[]): string {
  const s = [...new Set(days)].sort((a, b) => a - b);
  if (s.length === 7) return 'Every day';
  if (s.length === 0) return 'No days';
  const contiguous = s.every((d, i) => i === 0 || d === s[i - 1] + 1);
  if (contiguous && s.length > 2) return `${DAYS[s[0]]}–${DAYS[s[s.length - 1]]}`;
  return s.map((d) => DAYS[d]).join(', ');
}

/** Running total of savings over rows. */
export function cumulative(values: number[]): number[] {
  let acc = 0;
  return values.map((v) => Math.round((acc += v) * 100) / 100);
}
