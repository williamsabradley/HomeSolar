// Typed accessors for the free-form WidgetDef.options bag.
import type { WidgetDef } from '../../api/types';

type Opts = Record<string, unknown>;

export function optStr<T extends string = string>(o: Opts | undefined, key: string, dflt: NoInfer<T>): T {
  const v = o?.[key];
  return typeof v === 'string' && v !== '' ? (v as T) : dflt;
}

/** A finite number, or `dflt` (numeric strings are accepted). */
export function optNum(o: Opts | undefined, key: string): number | undefined;
export function optNum(o: Opts | undefined, key: string, dflt: number): number;
export function optNum(o: Opts | undefined, key: string, dflt?: number): number | undefined {
  const v = o?.[key];
  const n = typeof v === 'number' ? v : typeof v === 'string' && v.trim() !== '' ? Number(v) : NaN;
  return Number.isFinite(n) ? n : dflt;
}

export function optBool(o: Opts | undefined, key: string, dflt = false): boolean {
  const v = o?.[key];
  return typeof v === 'boolean' ? v : dflt;
}

export function optRecord(o: Opts | undefined, key: string): Record<string, string> {
  const v = o?.[key];
  if (!v || typeof v !== 'object' || Array.isArray(v)) return {};
  const out: Record<string, string> = {};
  for (const [k, x] of Object.entries(v)) if (typeof x === 'string') out[k] = x;
  return out;
}

export interface Threshold {
  value: number;
  color: string;
}

/**
 * Thresholds from options: an array of {value,color} or a string "50:#d29922, 80:#f85149"
 * (color optional, defaults by position). Sorted ascending.
 */
export function parseThresholds(v: unknown): Threshold[] {
  const dflt = ['#d29922', '#f85149', '#bc8cff', '#39c5cf'];
  const out: Threshold[] = [];
  if (Array.isArray(v)) {
    for (const t of v) {
      if (t && typeof t === 'object') {
        const value = Number((t as { value?: unknown }).value);
        const color = (t as { color?: unknown }).color;
        if (Number.isFinite(value)) out.push({ value, color: typeof color === 'string' && color ? color : dflt[out.length % dflt.length] });
      }
    }
  } else if (typeof v === 'string') {
    for (const part of v.split(/[,;]/)) {
      const [num, color] = part.split(':').map((s) => s.trim());
      if (num === undefined || num === '') continue;
      const value = Number(num);
      if (Number.isFinite(value)) out.push({ value, color: color || dflt[out.length % dflt.length] });
    }
  }
  return out.sort((a, b) => a.value - b.value);
}

/** Inverse of parseThresholds for text inputs. */
export function thresholdsToString(t: Threshold[]): string {
  return t.map((x) => `${x.value}:${x.color}`).join(', ');
}

/** Color for a value given thresholds (the highest threshold ≤ value wins), else `base`. */
export function thresholdColor(value: number | undefined, thresholds: Threshold[], base: string): string {
  if (value === undefined || !Number.isFinite(value)) return base;
  let c = base;
  for (const t of thresholds) if (value >= t.value) c = t.color;
  return c;
}

/** Return a copy of def with options[key] = value (undefined/'' removes the key). */
export function withOption(def: WidgetDef, key: string, value: unknown): WidgetDef {
  const options = { ...def.options };
  if (value === undefined || value === '') delete options[key];
  else options[key] = value;
  return { ...def, options };
}
