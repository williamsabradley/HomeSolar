// Shared API types. Keep in sync with API.md and the Rust structs in crates/server/src/routes.

export interface Tag {
  id: number;
  key: string;
  name: string;
  grp: string;
  address: number;
  fc: number;
  dtype: 'u16' | 'i16' | 'u32' | 'i32';
  scale: number;
  unit: string;
  kind: 'gauge' | 'counter' | 'daily' | 'state';
  enabled: boolean;
  verified: boolean;
  description: string;
  source: 'modbus' | 'virtual';
  expression: string | null;
}

export interface Latest {
  tag_id: number;
  key: string;
  name: string;
  unit: string;
  ts: string;
  value: number;
}

/** [ts_ms, avg, min, max] */
export type SeriesPoint = [number, number, number, number];

export interface Series {
  tag_id: number;
  key: string;
  name: string;
  unit: string;
  points: SeriesPoint[];
}

export type Tier = 'raw' | '1m' | '15m' | '1h' | '1d';

export interface SeriesResponse {
  tier: Tier;
  bucket_s: number;
  from: number;
  to: number;
  series: Series[];
}

/** A widget placed on a dashboard grid (react-grid-layout units, 12 columns). */
export interface WidgetDef {
  id: string;
  /** Registered widget type, e.g. 'line', 'bar', 'gauge', 'stat' — see widgets/registry.ts */
  type: string;
  title: string;
  /** Tag keys this widget displays. */
  tags: string[];
  x: number;
  y: number;
  w: number;
  h: number;
  /** Widget-specific options (colors, stacking, thresholds, min/max, range override, …). */
  options: Record<string, unknown>;
}

export interface Dashboard {
  id: number;
  slug: string;
  title: string;
  position: number;
  widgets: WidgetDef[];
  options: { range?: string | { from: string | number; to?: string | number }; refresh_s?: number } & Record<string, unknown>;
  created_at?: string;
  updated_at?: string;
}

/** A relative or absolute time range used by dashboards, widgets and trends. */
export interface TimeRange {
  from: string | number; // e.g. 'now-24h' or epoch ms
  to: string | number; // e.g. 'now' or epoch ms
}
