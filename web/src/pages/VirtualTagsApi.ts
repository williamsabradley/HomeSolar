// API calls and types for the virtual tags page (unit 11). Kept local to the page.
import { ApiError, del, get, post, put } from '../api/client';
import type { Tag } from '../api/types';

export interface VirtualTag extends Tag {
  latest_ts: string | null;
  latest_value: number | null;
}

export interface VirtualDraft {
  key: string;
  name: string;
  unit: string;
  grp: string;
  kind: Tag['kind'];
  expression: string;
  enabled: boolean;
  description: string;
}

export interface ValidateResult {
  ok: boolean;
  error?: string;
  /** Character offset of the error in the expression. */
  position?: number | null;
  refs: string[];
  value?: number | null;
  note?: string | null;
  warnings?: string[];
  stateful?: boolean;
}

export interface BackfillStatus {
  state: 'idle' | 'running' | 'done' | 'error' | 'interrupted';
  from?: string;
  to?: string;
  progress?: number;
  written?: number;
  phase?: string;
  error?: string;
  started_at?: string;
  finished_at?: string;
}

export const virtualsApi = {
  list: () => get<VirtualTag[]>('/virtuals'),
  create: (d: VirtualDraft) => post<VirtualTag>('/virtuals', d),
  update: (id: number, d: Partial<VirtualDraft>) => put<VirtualTag>(`/virtuals/${id}`, d),
  remove: (id: number) => del<{ ok: boolean }>(`/virtuals/${id}`),
  validate: (expression: string, key?: string) => post<ValidateResult>('/virtuals/validate', { expression, key }),
  backfill: (id: number, from: string | number, to: string | number) =>
    post<{ started: boolean }>(`/virtuals/${id}/backfill`, { from, to }),
  backfillStatus: (id: number) => get<BackfillStatus>(`/virtuals/${id}/backfill`),
};

export function errMsg(e: unknown): string {
  if (e instanceof ApiError) return e.message;
  return e instanceof Error ? e.message : String(e);
}

export function fmtValue(v: number | null | undefined, unit = ''): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—';
  const a = Math.abs(v);
  const s = a !== 0 && (a >= 1e6 || a < 1e-3) ? v.toExponential(3) : v.toLocaleString(undefined, { maximumFractionDigits: 3 });
  return unit ? `${s} ${unit}` : s;
}

export const KINDS: Tag['kind'][] = ['gauge', 'counter', 'daily', 'state'];

export const FUNCTION_HELP: [string, string][] = [
  ['+ - * / % ^', 'arithmetic; ^ is power (right-associative)'],
  ['< <= > >= == !=', 'comparisons (1 or 0)'],
  ['&& || !', 'logic (non-zero = true)'],
  ['if(cond, a, b)', 'a when cond is true, else b'],
  ['pi, e', 'constants'],
  ['abs sqrt cbrt exp ln log10', 'one argument'],
  ['log(x, base)', 'log(x) alone is base 10'],
  ['pow(x, y)', 'same as x ^ y'],
  ['min max sum avg(…)', 'any number of arguments'],
  ['clamp(x, lo, hi)', 'limit x to a range'],
  ['round(x[, decimals]) floor ceil', 'rounding'],
  ['sin cos tan asin acos atan', 'trigonometry (radians)'],
  ['atan2(y, x) hypot(x, y)', 'two-argument'],
  ['sinh cosh tanh', 'hyperbolic'],
  ['sign deg rad', 'sign, radians↔degrees'],
  ['integral(x)', 'kWh from a W value, accumulated over time (use kind "counter")'],
  ['delta(x)', 'change since the previous poll'],
  ['prev(x)', 'value at the previous poll'],
  ['avg_today(x)', 'time-weighted average since local midnight (resets daily)'],
];

export const EXAMPLES: { expr: string; label: string; unit: string }[] = [
  { expr: 'pv1_power * 0.1', label: 'Scale a value', unit: 'W' },
  { expr: 'load_power - ac_power', label: 'Difference of two tags', unit: 'W' },
  { expr: 'if(grid_import_power > 0, grid_import_power, -grid_export_power)', label: 'Signed grid power', unit: 'W' },
  { expr: 'integral(load_power)', label: 'Energy from power (kWh)', unit: 'kWh' },
  { expr: '100 * ac_power / max(pv_power, 1)', label: 'Inverter efficiency', unit: '%' },
  { expr: 'sqrt(pv1_voltage^2 + pv2_voltage^2)', label: 'Vector magnitude', unit: 'V' },
];
