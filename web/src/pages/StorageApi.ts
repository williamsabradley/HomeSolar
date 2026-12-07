// Storage (unit 4) API calls and types, kept local to the Storage page.
import { get, post, put } from '../api/client';

export interface StorageTable {
  name: string;
  tier: string;
  bytes: number;
  compressed_bytes?: number | null;
  uncompressed_bytes?: number | null;
  chunks: number;
  compressed_chunks: number;
  oldest: string | null;
  newest: string | null;
  /** Minimum coverage the rollover always keeps; null = never dropped automatically. */
  keep_days: number | null;
}

export interface DroppedChunk {
  table: string;
  range_start: string;
  range_end: string;
}

export interface RolloverSummary {
  ts: string;
  max_db_gb: number;
  before_bytes: number;
  after_bytes: number;
  dropped_chunks: DroppedChunk[];
  still_over_cap: boolean;
  message: string;
}

export interface StorageInfo {
  max_db_gb: number;
  target_fraction: number;
  total_bytes: number;
  tables: StorageTable[];
  last_check: string | null;
  last_message: string | null;
  over_cap: boolean;
  last_rollover: RolloverSummary | null;
}

export const storageApi = {
  info: () => get<StorageInfo>('/storage'),
  setCap: (max_db_gb: number) => put<{ max_db_gb: number }>('/storage', { max_db_gb }),
  rollover: () => post<RolloverSummary>('/storage/rollover'),
};

export const GB = 1024 ** 3;

export function fmtBytes(b: number | null | undefined): string {
  if (b === null || b === undefined) return '–';
  if (b >= GB) return `${(b / GB).toFixed(2)} GB`;
  if (b >= 1024 ** 2) return `${(b / 1024 ** 2).toFixed(1)} MB`;
  if (b >= 1024) return `${(b / 1024).toFixed(0)} kB`;
  return `${b} B`;
}

export function fmtDate(ts: string | null | undefined): string {
  return ts ? new Date(ts).toLocaleString() : '–';
}

export function coverageDays(t: StorageTable): number | null {
  if (!t.oldest || !t.newest) return null;
  return (new Date(t.newest).getTime() - new Date(t.oldest).getTime()) / 86_400_000;
}
