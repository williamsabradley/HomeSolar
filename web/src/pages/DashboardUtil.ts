// Unit 6: API calls and pure helpers for the dashboard builder (list page and dashboard page).
import { del, get, post, put } from '../api/client';
import type { Dashboard, TimeRange, WidgetDef } from '../api/types';

/** Window event that makes the nav (Layout) reload its dashboard list. */
export const DASHBOARDS_CHANGED = 'hs:dashboards-changed';
export const notifyDashboardsChanged = () => window.dispatchEvent(new Event(DASHBOARDS_CHANGED));

/** Body of GET /dashboards/:id/export and POST /dashboards/import. */
export interface DashboardExport {
  format: 'homesolar-dashboard';
  version: number;
  exported_at?: string;
  slug?: string;
  title: string;
  widgets: WidgetDef[];
  options: Dashboard['options'];
}

export const dashboardsApi = {
  list: () => get<Dashboard[]>('/dashboards'),
  get: (slug: string) => get<Dashboard>(`/dashboards/${encodeURIComponent(slug)}`),
  create: (title: string) => post<Dashboard>('/dashboards', { title }),
  update: (id: number, patch: Partial<Pick<Dashboard, 'title' | 'widgets' | 'options' | 'slug'>>) => put<Dashboard>(`/dashboards/${id}`, patch),
  remove: (id: number) => del<{ ok: boolean }>(`/dashboards/${id}`),
  order: (ids: number[]) => put<Dashboard[]>('/dashboards/order', ids),
  duplicate: (id: number) => post<Dashboard>(`/dashboards/${id}/duplicate`),
  exportJson: (id: number) => get<DashboardExport>(`/dashboards/${id}/export`),
  importJson: (data: unknown) => post<Dashboard>('/dashboards/import', data),
};

// ---------- time range ----------

export const RANGE_PRESETS: [string, string][] = [
  ['1h', 'Last hour'],
  ['6h', 'Last 6 hours'],
  ['24h', 'Last 24 hours'],
  ['7d', 'Last 7 days'],
  ['30d', 'Last 30 days'],
  ['90d', 'Last 90 days'],
  ['1y', 'Last year'],
];
export const DEFAULT_PRESET = '24h';

export const REFRESH_CHOICES: [number, string][] = [
  [0, 'Off'],
  [10, '10s'],
  [30, '30s'],
  [60, '1m'],
  [300, '5m'],
];

const DURATION_RE = /^\d+(s|m|h|d|w|M|y)$/;
const RELATIVE_RE = /^now(-\d+(s|m|h|d|w|M|y))?$/;

/** A range endpoint as accepted by the server: epoch ms, 'now', 'now-6h' or an ISO date. */
export function validEndpoint(v: unknown): v is string | number {
  if (typeof v === 'number') return Number.isFinite(v);
  if (typeof v !== 'string' || v.trim() === '') return false;
  const s = v.trim();
  return RELATIVE_RE.test(s) || /^\d+$/.test(s) || !Number.isNaN(Date.parse(s));
}

/** Normalise numeric strings ('1700000000000') to numbers so ranges compare and display consistently. */
function endpoint(v: string | number): string | number {
  return typeof v === 'string' && /^\d+$/.test(v.trim()) ? Number(v.trim()) : v;
}

/** The dashboard's saved default range (options.range: '24h' preset or {from,to}). */
export function rangeFromOptions(options: Dashboard['options'] | undefined): TimeRange {
  const r = options?.range;
  if (typeof r === 'string') {
    const s = r.trim();
    if (DURATION_RE.test(s)) return { from: `now-${s}`, to: 'now' };
    if (RELATIVE_RE.test(s) && s !== 'now') return { from: s, to: 'now' };
  } else if (r && typeof r === 'object' && validEndpoint(r.from)) {
    return { from: endpoint(r.from), to: validEndpoint(r.to) ? endpoint(r.to) : 'now' };
  }
  return { from: `now-${DEFAULT_PRESET}`, to: 'now' };
}

/** Range from the URL (?from=&to=), which overrides the saved one so links can be shared. */
export function rangeFromQuery(q: URLSearchParams): TimeRange | undefined {
  const from = q.get('from');
  if (!validEndpoint(from)) return undefined;
  const to = q.get('to');
  return { from: endpoint(from), to: validEndpoint(to) ? endpoint(to) : 'now' };
}

/** The preset ('24h') a range corresponds to, if any. */
export function presetOf(r: TimeRange): string | undefined {
  if (r.to !== 'now' || typeof r.from !== 'string' || !r.from.startsWith('now-')) return undefined;
  const d = r.from.slice(4);
  return RANGE_PRESETS.some(([p]) => p === d) ? d : undefined;
}

/** How a range is stored in dashboard options. */
export function rangeToOption(r: TimeRange): string | { from: string | number; to: string | number } {
  return presetOf(r) ?? (typeof r.from === 'string' && r.from.startsWith('now-') && r.to === 'now' ? r.from.slice(4) : { from: r.from, to: r.to });
}

export function sameRange(a: TimeRange, b: TimeRange): boolean {
  return String(a.from) === String(b.from) && String(a.to) === String(b.to);
}

/** Human label for a range: preset name, 'Last 3d', or 'dd/mm hh:mm → …'. */
export function rangeLabel(r: TimeRange): string {
  const p = presetOf(r);
  if (p) return RANGE_PRESETS.find(([k]) => k === p)![1];
  if (typeof r.from === 'string' && r.from.startsWith('now-') && r.to === 'now') return `Last ${r.from.slice(4)}`;
  const fmt = (v: string | number) => {
    if (v === 'now') return 'now';
    const ms = typeof v === 'number' ? v : Date.parse(v);
    return Number.isNaN(ms) ? String(v) : new Date(ms).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' });
  };
  return `${fmt(r.from)} → ${fmt(r.to)}`;
}

/** epoch ms -> value for <input type="datetime-local"> (local time). */
export function toLocalInput(ms: number): string {
  const d = new Date(ms - new Date(ms).getTimezoneOffset() * 60_000);
  return d.toISOString().slice(0, 16);
}

/** <input type="datetime-local"> value -> epoch ms (local time), or undefined. */
export function fromLocalInput(s: string): number | undefined {
  if (!s) return undefined;
  const ms = new Date(s).getTime();
  return Number.isNaN(ms) ? undefined : ms;
}

// ---------- widgets / layout ----------

export interface GridItem {
  i: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

/** A widget id not used on this dashboard. */
export function newWidgetId(existing: WidgetDef[]): string {
  const used = new Set(existing.map((w) => w.id));
  for (;;) {
    const id = `w${Math.random().toString(36).slice(2, 8)}`;
    if (!used.has(id)) return id;
  }
}

/** First free row below every widget. */
export function bottomY(widgets: WidgetDef[]): number {
  return widgets.reduce((m, w) => Math.max(m, w.y + w.h), 0);
}

/** Desktop grid layout (12 columns), clamped so stored values always fit the grid. */
export function gridLayout(widgets: WidgetDef[], cols = 12): GridItem[] {
  return widgets.map((d) => {
    const w = Math.max(1, Math.min(cols, Math.round(d.w)));
    return { i: d.id, x: Math.max(0, Math.min(cols - w, Math.round(d.x))), y: Math.max(0, Math.round(d.y)), w, h: Math.max(1, Math.round(d.h)) };
  });
}

/** Mobile layout: one column, widgets stacked in reading order (top-to-bottom, left-to-right). */
export function stackedLayout(widgets: WidgetDef[]): GridItem[] {
  const sorted = [...gridLayout(widgets)].sort((a, b) => a.y - b.y || a.x - b.x);
  let y = 0;
  return sorted.map((it) => {
    const out = { i: it.i, x: 0, y, w: 1, h: it.h };
    y += it.h;
    return out;
  });
}

/** Copy grid positions from a react-grid-layout layout back into the widget defs. */
export function applyLayout(widgets: WidgetDef[], layout: GridItem[]): WidgetDef[] {
  const byId = new Map(layout.map((l) => [l.i, l]));
  let changed = false;
  const out = widgets.map((w) => {
    const l = byId.get(w.id);
    if (!l || (l.x === w.x && l.y === w.y && l.w === w.w && l.h === w.h)) return w;
    changed = true;
    return { ...w, x: l.x, y: l.y, w: l.w, h: l.h };
  });
  return changed ? out : widgets;
}

/** A copy of `def` placed directly below it (other widgets are pushed down by the grid). */
export function duplicateWidget(widgets: WidgetDef[], def: WidgetDef): WidgetDef {
  return { ...def, id: newWidgetId(widgets), title: def.title ? `${def.title} (copy)` : '', y: def.y + def.h, options: structuredCloneJson(def.options) };
}

function structuredCloneJson<T>(v: T): T {
  return JSON.parse(JSON.stringify(v ?? {})) as T;
}

/** True when title, widgets and options are unchanged (canonical JSON comparison). */
export function sameDashboard(a: { title: string; widgets: WidgetDef[]; options: unknown }, b: { title: string; widgets: WidgetDef[]; options: unknown }): boolean {
  return a.title === b.title && JSON.stringify(a.widgets) === JSON.stringify(b.widgets) && JSON.stringify(a.options) === JSON.stringify(b.options);
}

// ---------- misc ----------

/** "3 min ago", "2 h ago", "5 d ago" or a date. */
export function ago(iso: string | undefined, now = Date.now()): string {
  if (!iso) return '';
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return '';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86_400) return `${Math.floor(s / 3600)} h ago`;
  if (s < 30 * 86_400) return `${Math.floor(s / 86_400)} d ago`;
  return new Date(ms).toLocaleDateString();
}

/** Trigger a browser download of `data` as pretty-printed JSON. */
export function downloadJson(filename: string, data: unknown): void {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export const errText = (e: unknown) => (e instanceof Error ? e.message : String(e));
