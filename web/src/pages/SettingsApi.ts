// Unit 2 API helpers (kept local to the Settings page to avoid churn in api/client.ts).
import { del, get, post, put, qs } from '../api/client';
import type { Tag } from '../api/types';

export interface ModbusSettings {
  host: string;
  port: number;
  unit_id: number;
  poll_interval_s: number;
  simulator: boolean;
}

export interface CollectorStatus {
  connected: boolean;
  simulator: boolean;
  last_poll: string | null;
  last_error: string | null;
  poll_ms: number;
  values?: number;
}

/** Tag row as returned by /api/tags (adds the unit-2 user_modified flag). */
export interface CatalogTag extends Tag {
  user_modified: boolean;
}

export type TagPatch = Partial<
  Pick<Tag, 'name' | 'grp' | 'unit' | 'scale' | 'enabled' | 'kind' | 'description' | 'address' | 'fc' | 'dtype'>
> & { user_modified?: boolean };

export interface NewTag {
  key: string;
  name: string;
  grp: string;
  address: number;
  fc: number;
  dtype: Tag['dtype'];
  scale: number;
  unit: string;
  kind: Tag['kind'];
  enabled: boolean;
  description: string;
}

export interface TestReadResult {
  fc: number;
  address: number;
  count: number;
  words: number[];
  raw: number | null;
  value: number | null;
  ms: number;
  /** Unit 12: 'collector' (read by the running collector) or 'direct' (own connection). */
  via?: 'collector' | 'direct';
  /** True when the collector answered from its simulator (not the inverter). */
  simulated?: boolean;
}

export type TestReadRequest =
  | { tag_id: number | string }
  | { address: number; count?: number; fc?: number; dtype?: string; scale?: number };

export const settingsApi = {
  modbus: () => get<ModbusSettings | null>('/settings/modbus'),
  saveModbus: (s: ModbusSettings) => put<ModbusSettings>('/settings/modbus', s),
  status: () => get<CollectorStatus | null>('/collector/status'),
  tags: () => get<CatalogTag[]>('/tags'),
  updateTag: (id: number, patch: TagPatch) => put<CatalogTag>(`/tags/${id}`, patch),
  createTag: (t: NewTag) => post<CatalogTag>('/tags', t),
  deleteTag: (id: number, force = false) =>
    del<{ ok: boolean }>(`/tags/${id}${qs({ force: force ? 'true' : undefined })}`),
  testRead: (req: TestReadRequest) => post<TestReadResult>('/modbus/test-read', req),
};

export const DTYPES: Tag['dtype'][] = ['u16', 'i16', 'u32', 'i32'];
export const KINDS: Tag['kind'][] = ['gauge', 'counter', 'daily', 'state'];

export function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function fmtNum(v: number | null | undefined, digits = 2): string {
  if (v === null || v === undefined || !Number.isFinite(v)) return '—';
  return Number.isInteger(v) ? String(v) : v.toFixed(digits);
}
