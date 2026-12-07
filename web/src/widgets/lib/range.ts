// Time range helpers shared by all widgets.
import type { TimeRange } from '../../api/types';

const UNIT_MS: Record<string, number> = {
  s: 1000,
  m: 60_000,
  h: 3_600_000,
  d: 86_400_000,
  w: 7 * 86_400_000,
  M: 30 * 86_400_000,
  y: 365 * 86_400_000,
};

const DURATION_RE = /^(\d+)(s|m|h|d|w|M|y)$/;
// Integer counts only, matching the server's parser.
const RELATIVE_RE = /^now(?:-(\d+)(s|m|h|d|w|M|y))?$/;

/** Parse a duration such as '7d' or '15m' into ms (undefined when not a duration). */
export function parseDuration(s: string): number | undefined {
  const m = DURATION_RE.exec(s.trim());
  return m ? Number(m[1]) * UNIT_MS[m[2]] : undefined;
}

/**
 * Normalise a widget range override into a TimeRange.
 * Accepts '7d' (= last 7 days), 'now-7d', or an object {from,to}. Anything else yields undefined.
 */
export function parseOverride(override: unknown): TimeRange | undefined {
  if (override === undefined || override === null || override === '') return undefined;
  if (typeof override === 'string') {
    const s = override.trim();
    if (DURATION_RE.test(s)) return { from: `now-${s}`, to: 'now' };
    if (RELATIVE_RE.test(s) && s !== 'now') return { from: s, to: 'now' };
    return undefined;
  }
  if (typeof override === 'object') {
    const o = override as { from?: unknown; to?: unknown };
    const ok = (v: unknown) => typeof v === 'number' || (typeof v === 'string' && v !== '');
    if (ok(o.from)) return { from: o.from as string | number, to: ok(o.to) ? (o.to as string | number) : 'now' };
  }
  return undefined;
}

/** The effective range of a widget: `override` (def.options.range) wins over the dashboard range. */
export function resolveRange(range: TimeRange | undefined, override?: unknown): TimeRange {
  return parseOverride(override) ?? range ?? { from: 'now-24h', to: 'now' };
}

/** Convert a range endpoint (epoch ms, numeric string, 'now', 'now-6h', ISO date) to epoch ms. */
export function toMs(t: string | number, now: number = Date.now()): number {
  if (typeof t === 'number') return t;
  const s = t.trim();
  const rel = RELATIVE_RE.exec(s);
  if (rel) return rel[1] ? now - Number(rel[1]) * UNIT_MS[rel[2]] : now;
  if (/^\d+$/.test(s)) return Number(s);
  const d = Date.parse(s);
  return Number.isNaN(d) ? now : d;
}

/** Resolve a range to absolute [from, to] epoch ms. */
export function rangeToMs(range: TimeRange, now: number = Date.now()): { from: number; to: number } {
  return { from: toMs(range.from, now), to: toMs(range.to, now) };
}

/** True when the range ends at 'now' (so it should be refreshed periodically). */
export function isLive(range: TimeRange): boolean {
  return typeof range.to === 'string' && range.to.trim().startsWith('now');
}

/** Number of points for a fetch, clamped to the server's accepted 10..20000. */
export function clampPoints(n: number): number {
  if (!Number.isFinite(n)) return 1000;
  return Math.max(10, Math.min(20000, Math.round(n)));
}
