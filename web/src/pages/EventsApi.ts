// Events, faults & alerts (unit 10): API calls, types and pure helpers.
import { get, post, put, qs } from '../api/client';

export type Severity = 'info' | 'warning' | 'fault';
export const SEVERITIES: Severity[] = ['fault', 'warning', 'info'];

export interface EventRow {
  id: number;
  ts: string;
  severity: Severity;
  kind: string;
  source: string;
  code: number | null;
  tag: string | null;
  message: string;
  value: number | null;
  data: Record<string, unknown>;
  cleared_at: string | null;
  acknowledged_at: string | null;
  acknowledged_by: string | null;
  active: boolean;
}

export interface EventPage {
  total: number;
  limit: number;
  offset: number;
  events: EventRow[];
}

export interface EventQuery {
  from?: string;
  to?: string;
  severity?: Severity[];
  kind?: string;
  active?: boolean;
  q?: string;
  limit?: number;
  offset?: number;
}

export type Op = '>' | '<' | '>=' | '<=' | '==';
export const OPS: Op[] = ['>', '>=', '<', '<=', '=='];

export interface Rule {
  id: string;
  tag: string;
  op: Op;
  value: number;
  for_s: number;
  severity: Severity;
  message: string;
  enabled: boolean;
}

export interface Counts {
  info: number;
  warning: number;
  fault: number;
  total: number;
}

export interface EventSummary {
  last_24h: Counts;
  last_7d: Counts;
  active: Counts;
  active_unacknowledged: Counts;
  active_count: number;
}

export interface DayCounts {
  date: string;
  info: number;
  warning: number;
  fault: number;
}

/** Kinds the detector writes (for the filter). */
export const KINDS: { value: string; label: string }[] = [
  { value: 'fault', label: 'Fault' },
  { value: 'status_change', label: 'Status change' },
  { value: 'derating', label: 'Derating' },
  { value: 'collector_disconnected', label: 'Collector disconnected' },
  { value: 'stale_data', label: 'Stale data' },
  { value: 'over_temperature', label: 'Over-temperature' },
  { value: 'grid_voltage', label: 'Grid voltage' },
  { value: 'grid_frequency', label: 'Grid frequency' },
  { value: 'pv_voltage', label: 'PV voltage' },
  { value: 'rule', label: 'Rule' },
  { value: 'daily_summary', label: 'Daily summary' },
];

export function kindLabel(kind: string): string {
  return KINDS.find((k) => k.value === kind)?.label ?? kind;
}

export const eventsApi = {
  list: (q: EventQuery) =>
    get<EventPage>(
      `/events${qs({
        from: q.from,
        to: q.to,
        severity: q.severity?.join(','),
        kind: q.kind,
        active: q.active === undefined ? undefined : String(q.active),
        q: q.q,
        limit: q.limit,
        offset: q.offset,
      })}`,
    ),
  active: () => get<EventRow[]>('/events/active'),
  ack: (id: number) => post<EventRow>(`/events/${id}/ack`),
  ackAll: () => post<{ acknowledged: number }>('/events/ack-all'),
  summary: () => get<EventSummary>('/events/summary'),
  daily: (days: number) => get<DayCounts[]>(`/events/daily${qs({ days })}`),
  rules: () => get<Rule[]>('/events/rules'),
  saveRules: (rules: Rule[]) => put<Rule[]>('/events/rules', rules),
};

/** Fired after an acknowledge so the banner and the page refresh at once. */
export const EVENTS_CHANGED = 'hs:events-changed';
export function notifyEventsChanged() {
  window.dispatchEvent(new Event(EVENTS_CHANGED));
}

const RANK: Record<Severity, number> = { fault: 2, warning: 1, info: 0 };

/** Active, unacknowledged warnings/faults, most severe first, then newest. */
export function bannerEvents(active: EventRow[]): EventRow[] {
  return active
    .filter((e) => e.active && !e.acknowledged_at && e.severity !== 'info')
    .sort((a, b) => RANK[b.severity] - RANK[a.severity] || b.ts.localeCompare(a.ts) || b.id - a.id);
}

/** One-off events are stored already cleared at their own timestamp. */
export function isInstant(e: EventRow): boolean {
  return e.cleared_at !== null && Date.parse(e.cleared_at) === Date.parse(e.ts);
}

export function fmtTime(iso: string, now = new Date()): string {
  const d = new Date(iso);
  const sameDay = d.toDateString() === now.toDateString();
  return sameDay
    ? d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' })
    : d.toLocaleString(undefined, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
}

/** Human duration between two instants, e.g. "3 min", "2 h 5 min". */
export function fmtDuration(fromIso: string, toIso: string | number): string {
  const ms = (typeof toIso === 'number' ? toIso : Date.parse(toIso)) - Date.parse(fromIso);
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  if (h < 48) return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
  return `${Math.floor(h / 24)} d`;
}

/** Client-side rule check mirroring the server's validation (the server has the final say). */
export function ruleError(r: Rule, tagKeys: Set<string>): string | null {
  if (!tagKeys.has(r.tag)) return 'Pick a tag';
  if (!Number.isFinite(r.value)) return 'Value must be a number';
  if (!Number.isFinite(r.for_s) || r.for_s < 0 || r.for_s > 86400) return 'Duration must be 0–86400 s';
  if (r.message.length > 200) return 'Message is longer than 200 characters';
  return null;
}

export function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
