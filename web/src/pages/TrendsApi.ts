// Trend explorer (unit 9): API client, types and pure helpers (URL state, axes, ranges, labels).
import { del, get, post, put, qs } from '../api/client';
import type { Tier, TimeRange, WidgetDef } from '../api/types';

export type AxisSide = 'auto' | 'left' | 'right';
export type SeriesStyle = 'line' | 'area' | 'step' | 'bar';
export type CompareMode = 'off' | 'day' | 'week' | 'month';

export const PRESETS = ['1h', '6h', '24h', '7d', '30d', '90d', '1y', 'all'] as const;
export type Preset = (typeof PRESETS)[number];
export const STYLES: SeriesStyle[] = ['line', 'area', 'step', 'bar'];
export const COMPARE_MODES: CompareMode[] = ['off', 'day', 'week', 'month'];
export const MAX_TAGS = 16;

/** One plotted tag of a trend. */
export interface TrendTag {
  key: string;
  color?: string;
  axis: AxisSide;
  style: SeriesStyle;
  show_minmax: boolean;
}

export type TrendRange = { preset: Preset } | { from: string | number; to: string | number };

export interface TrendConfig {
  tags: TrendTag[];
  range: TrendRange;
  compare: CompareMode;
  follow: boolean;
  refresh_s: number;
}

export interface SavedTrend {
  id: number;
  name: string;
  config: TrendConfig;
  created_at: string;
  updated_at: string;
}

export interface TagStats {
  tag_id: number;
  key: string;
  name: string;
  unit: string;
  kind: string;
  count: number;
  min: number | null;
  max: number | null;
  avg: number | null;
  first: number | null;
  first_ts: number | null;
  last: number | null;
  last_ts: number | null;
  delta: number | null;
  integral_kwh: number | null;
}

export interface StatsResponse {
  from: number;
  to: number;
  tier: Tier;
  bucket_s: number;
  stats: TagStats[];
}

export const trendsApi = {
  list: () => get<SavedTrend[]>('/trends'),
  get: (id: number) => get<SavedTrend>(`/trends/${id}`),
  create: (name: string, config: TrendConfig) => post<SavedTrend>('/trends', { name, config }),
  update: (id: number, body: { name?: string; config?: TrendConfig }) => put<SavedTrend>(`/trends/${id}`, body),
  remove: (id: number) => del<{ ok: boolean; id: number }>(`/trends/${id}`),
  stats: (tags: string[], from: string | number, to: string | number, signal?: AbortSignal) =>
    get<StatsResponse>(`/trends/stats${qs({ tags: tags.join(','), from, to })}`, signal),
  tiers: () => get<{ tier: Tier; bucket_s: number; oldest: number | null; newest: number | null }[]>('/series/tiers'),
};

/** URL of a CSV export of `tags` over [from, to] (native rows of `tier`). */
export function exportUrl(tags: string[], from: number, to: number, tier: Tier | undefined, minmax: boolean): string {
  return `/api/trends/export.csv${qs({ tags: tags.join(','), from: Math.round(from), to: Math.round(to), tier, minmax: minmax ? 1 : undefined })}`;
}

// ---------- tags ----------

export function newTrendTag(key: string): TrendTag {
  return { key, axis: 'auto', style: 'line', show_minmax: true };
}

const HEX_RE = /^[0-9a-fA-F]{3}([0-9a-fA-F]{3})?$/;

// ---------- URL state ----------

/** Page state that lives in the URL (`?tags=&from=&to=&compare=&trend=`). */
export interface UrlState {
  tags: TrendTag[];
  range: TimeRange;
  compare: CompareMode;
  trend?: number;
}

/**
 * Encode one tag: the key, then `~`-separated non-default attributes: style (area|step|bar),
 * axis (`l`/`r`), `nb` (no min/max band) and the color as hex without `#`.
 */
export function encodeTag(t: TrendTag): string {
  const parts = [t.key];
  if (t.style !== 'line') parts.push(t.style);
  if (t.axis !== 'auto') parts.push(t.axis === 'left' ? 'l' : 'r');
  if (!t.show_minmax) parts.push('nb');
  if (t.color && HEX_RE.test(t.color.replace(/^#/, ''))) parts.push(t.color.replace(/^#/, '').toLowerCase());
  return parts.join('~');
}

export function decodeTag(s: string): TrendTag | undefined {
  const [key, ...attrs] = s.split('~').map((x) => x.trim());
  if (!key || !/^[A-Za-z0-9_]+$/.test(key)) return undefined;
  const t = newTrendTag(key);
  for (const a of attrs) {
    if ((STYLES as string[]).includes(a)) t.style = a as SeriesStyle;
    else if (a === 'l') t.axis = 'left';
    else if (a === 'r') t.axis = 'right';
    else if (a === 'nb') t.show_minmax = false;
    else if (HEX_RE.test(a)) t.color = `#${a.toLowerCase()}`;
  }
  return t;
}

const REL_RE = /^now(-\d+[smhdwMy])?$/;

/** A range endpoint from the URL: 'now', 'now-6h', 'all' (from only) or epoch ms. */
function decodeTime(s: string | null, allowAll: boolean): string | number | undefined {
  if (s === null) return undefined;
  const v = s.trim();
  if (REL_RE.test(v)) return v;
  if (allowAll && v === 'all') return v;
  if (/^\d{10,}$/.test(v)) return Number(v);
  const d = Date.parse(v);
  return Number.isNaN(d) ? undefined : d;
}

export function encodeUrlState(s: UrlState): URLSearchParams {
  const p = new URLSearchParams();
  if (s.trend !== undefined) p.set('trend', String(s.trend));
  if (s.tags.length) p.set('tags', s.tags.map(encodeTag).join(','));
  p.set('from', String(s.range.from));
  p.set('to', String(s.range.to));
  if (s.compare !== 'off') p.set('compare', s.compare);
  return p;
}

/** Decode URL state; missing or invalid parts are undefined (the caller applies defaults). */
export function decodeUrlState(p: URLSearchParams): Partial<UrlState> {
  const out: Partial<UrlState> = {};
  const tags = p.get('tags');
  if (tags !== null) {
    const seen = new Set<string>();
    out.tags = tags
      .split(',')
      .map(decodeTag)
      .filter((t): t is TrendTag => !!t && !seen.has(t.key) && !!seen.add(t.key))
      .slice(0, MAX_TAGS);
  }
  const from = decodeTime(p.get('from'), true);
  const to = decodeTime(p.get('to'), false) ?? (from !== undefined ? 'now' : undefined);
  // 'all' is a preset: it only pairs with 'now'.
  if (from !== undefined && to !== undefined && (from !== 'all' || to === 'now')) out.range = { from, to };
  const c = p.get('compare');
  if (c && (COMPARE_MODES as string[]).includes(c)) out.compare = c as CompareMode;
  const id = Number(p.get('trend'));
  if (p.get('trend') && Number.isInteger(id) && id > 0) out.trend = id;
  return out;
}

// ---------- ranges ----------

const UNIT_MS: Record<string, number> = { s: 1e3, m: 6e4, h: 3.6e6, d: 8.64e7, w: 6.048e8, M: 2.592e9, y: 3.1536e10 };

export function presetRange(p: Preset): TimeRange {
  return { from: p === 'all' ? 'all' : `now-${p}`, to: 'now' };
}

/** The preset a range corresponds to, if any. */
export function rangePreset(r: TimeRange): Preset | undefined {
  if (r.to !== 'now' || typeof r.from !== 'string') return undefined;
  if (r.from === 'all') return 'all';
  const m = /^now-(.+)$/.exec(r.from);
  return m && (PRESETS as readonly string[]).includes(m[1]) ? (m[1] as Preset) : undefined;
}

/** Follow mode: the range ends at 'now' and moves with time. */
export function isFollowing(r: TimeRange): boolean {
  return r.to === 'now';
}

/** Endpoint to epoch ms. `all` resolves to `oldest` (or 1 year back when unknown). */
export function endpointMs(t: string | number, now: number, oldest?: number): number {
  if (typeof t === 'number') return t;
  if (t === 'all') return oldest ?? now - UNIT_MS.y;
  const m = /^now(?:-(\d+)([smhdwMy]))?$/.exec(t);
  if (m) return m[1] ? now - Number(m[1]) * UNIT_MS[m[2]] : now;
  const d = Date.parse(t);
  return Number.isNaN(d) ? now : d;
}

export function rangeMs(r: TimeRange, now: number, oldest?: number): { from: number; to: number } {
  return { from: endpointMs(r.from, now, oldest), to: endpointMs(r.to, now, oldest) };
}

/**
 * Previous/next period: shift the window by its own span. Shifting forward past now returns to
 * follow mode with the same span (relative when the span matches a preset).
 */
export function shiftRange(r: TimeRange, dir: -1 | 1, now: number, oldest?: number): TimeRange {
  const { from, to } = rangeMs(r, now, oldest);
  const span = Math.max(1000, to - from);
  const nf = from + dir * span;
  const nt = to + dir * span;
  if (dir > 0 && nt >= now) return followRange(span);
  return { from: Math.round(nf), to: Math.round(nt) };
}

/** A following range of `span` ms ending now (a preset string when one matches). */
export function followRange(span: number): TimeRange {
  for (const p of PRESETS) {
    if (p !== 'all' && Math.abs(endpointMs(`now-${p}`, 0) + span) < 1000) return presetRange(p);
  }
  const s = Math.max(1, Math.round(span / 1000));
  return { from: `now-${s}s`, to: 'now' };
}

/** Saved-config range for a page range. */
export function toTrendRange(r: TimeRange): TrendRange {
  const p = rangePreset(r);
  return p ? { preset: p } : { from: r.from, to: r.to };
}

export function fromTrendRange(r: TrendRange): TimeRange {
  return 'preset' in r ? presetRange(r.preset) : { from: r.from, to: r.to };
}

/** Shift (ms) of a compare overlay; `month` is the calendar month before `from`. */
export function compareShift(mode: CompareMode, from: number): number {
  if (mode === 'day') return UNIT_MS.d;
  if (mode === 'week') return UNIT_MS.w;
  if (mode === 'month') {
    const d = new Date(from);
    const day = d.getDate();
    d.setDate(1);
    d.setMonth(d.getMonth() - 1);
    const last = new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();
    d.setDate(Math.min(day, last));
    return from - d.getTime();
  }
  return 0;
}

/** Auto-refresh period in follow mode: ~1/300 of the span, 10 s .. 5 min. */
export function refreshMsFor(spanMs: number): number {
  return Math.min(300_000, Math.max(10_000, Math.round(spanMs / 300 / 1000) * 1000));
}

// ---------- axes ----------

export interface AxisDef {
  unit: string;
  side: 'left' | 'right';
  /** Pixel offset from the grid edge (0 for the first axis on a side). */
  offset: number;
}

/**
 * Y axes by unit: tags with the same unit share an axis. An explicit side gives the unit an axis on
 * that side; `auto` tags join an existing axis of their unit, otherwise a new unit gets the left
 * side while it is free and the right side after that. Several axes on one side are offset.
 */
export function assignAxes(tags: { key: string; unit: string; axis: AxisSide }[], offsetPx = 56): { axes: AxisDef[]; index: Record<string, number> } {
  const axes: AxisDef[] = [];
  const index: Record<string, number> = {};
  const find = (unit: string, side?: 'left' | 'right') => axes.findIndex((a) => a.unit === unit && (!side || a.side === side));
  const add = (unit: string, side: 'left' | 'right') => {
    axes.push({ unit, side, offset: axes.filter((a) => a.side === side).length * offsetPx });
    return axes.length - 1;
  };
  for (const t of tags) {
    if (t.axis === 'auto') continue;
    const i = find(t.unit, t.axis);
    index[t.key] = i >= 0 ? i : add(t.unit, t.axis);
  }
  for (const t of tags) {
    if (t.axis !== 'auto') continue;
    const i = find(t.unit);
    index[t.key] = i >= 0 ? i : add(t.unit, axes.some((a) => a.side === 'left') ? 'right' : 'left');
  }
  return { axes, index };
}

// ---------- labels ----------

/** Duration label: 5 → "5 s", 60 → "1 min", 3600 → "1 h", 86400 → "1 d". */
export function fmtDuration(s: number): string {
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.round(s / 60)} min`;
  if (s < 86400) return `${+(s / 3600).toFixed(1)} h`;
  return `${+(s / 86400).toFixed(1)} d`;
}

/** Resolution badge: "raw 5 s", "1 min avg", "1 h avg" (re-bucketed raw: "1 min avg (raw)"). */
export function tierLabel(tier: Tier, bucketS: number): string {
  if (tier === 'raw') return bucketS < 60 ? `raw ${fmtDuration(Math.max(1, bucketS))}` : `${fmtDuration(bucketS)} avg (raw)`;
  return `${fmtDuration(bucketS)} avg`;
}

/** Value for a `datetime-local` input (local time). */
export function toLocalInput(ms: number): string {
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function fromLocalInput(s: string): number | undefined {
  const d = new Date(s);
  return Number.isNaN(d.getTime()) ? undefined : d.getTime();
}

/** Saved config of the current page state. */
export function buildConfig(tags: TrendTag[], range: TimeRange, compare: CompareMode): TrendConfig {
  return { tags, range: toTrendRange(range), compare, follow: isFollowing(range), refresh_s: 0 };
}

/** Normalise a saved config (older or hand-written ones may miss fields). */
export function normaliseConfig(c: Partial<TrendConfig> | undefined): { tags: TrendTag[]; range: TimeRange; compare: CompareMode } {
  const tags = (c?.tags ?? []).map((t) => ({ ...newTrendTag(t.key), ...t }));
  const range = c?.range ? fromTrendRange(c.range) : presetRange('24h');
  const compare = c?.compare && COMPARE_MODES.includes(c.compare) ? c.compare : 'off';
  return { tags, range, compare };
}

/** A dashboard `line` widget for the current trend (unit 7 options). */
export function lineWidget(tags: TrendTag[], range: TimeRange, oldest?: number, now: number = Date.now()): Omit<WidgetDef, 'id' | 'x' | 'y' | 'title'> {
  const p = rangePreset(range);
  const r = rangeMs(range, now, oldest);
  const colors: Record<string, string> = {};
  for (const t of tags) if (t.color) colors[t.key] = t.color;
  const styles = [...new Set(tags.map((t) => t.style))];
  const options: Record<string, unknown> = {
    // A following range keeps sliding: presets as '7d', other relative starts as 'now-…'.
    range:
      p && p !== 'all'
        ? p
        : isFollowing(range)
          ? { from: typeof range.from === 'string' && range.from !== 'all' ? range.from : Math.round(r.from), to: 'now' }
          : { from: Math.round(r.from), to: Math.round(r.to) },
    band: tags.some((t) => t.show_minmax),
  };
  if (Object.keys(colors).length) options.colors = colors;
  if (styles.length === 1 && styles[0] !== 'bar') options.style = styles[0];
  return { type: 'line', tags: tags.map((t) => t.key), w: 12, h: 5, options };
}
