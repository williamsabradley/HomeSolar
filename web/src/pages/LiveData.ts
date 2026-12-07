// Live view (unit 8): WebSocket feed with reconnect/backoff and polling fallback, plus pure helpers.
import { useEffect, useState } from 'react';
import { api, get } from '../api/client';
import type { Latest } from '../api/types';

/** settings key `collector_status` (see API.md unit 1). */
export interface CollectorStatus {
  connected?: boolean;
  simulator?: boolean;
  last_poll?: string | null;
  last_error?: string | null;
  poll_ms?: number;
  values?: number;
  errors?: { block: string; error: string }[];
  discarded?: number;
  reconnects?: number;
  consecutive_failures?: number;
}

export type LiveMessage =
  | { type: 'snapshot' | 'update'; values: Latest[]; status: CollectorStatus | null }
  | { type: 'ping' | 'pong' };

/** live = WebSocket open; reconnecting = WS down, retrying (values come from polling meanwhile). */
export type ConnState = 'connecting' | 'live' | 'reconnecting';

export type LatestMap = Map<string, Latest>;

/** Apply a snapshot (replace) or update (merge, never going back in time) to the value map. */
export function applyMessage(prev: LatestMap, msg: LiveMessage): LatestMap {
  if (msg.type === 'snapshot') return new Map(msg.values.map((v) => [v.key, v]));
  if (msg.type !== 'update' || msg.values.length === 0) return prev;
  const next = new Map(prev);
  for (const v of msg.values) {
    const cur = next.get(v.key);
    if (!cur || Date.parse(v.ts) >= Date.parse(cur.ts)) next.set(v.key, v);
  }
  return next;
}

/** Reconnect delay: 1 s, 2 s, 4 s … capped at 30 s, with ±20 % jitter. */
export function backoffMs(attempt: number, rand: number = Math.random()): number {
  const base = Math.min(30_000, 1000 * Math.pow(2, Math.max(0, attempt)));
  return Math.round(base * (0.8 + 0.4 * rand));
}

export function wsUrl(loc: { protocol: string; host: string } = window.location): string {
  return `${loc.protocol === 'https:' ? 'wss' : 'ws'}://${loc.host}/api/live/ws`;
}

/** No message (the server sends a ping every 20 s) for this long → treat the socket as dead. */
const WATCHDOG_MS = 50_000;
/** Poll interval of the fallback while the socket is down. */
const POLL_MS = 5000;

export interface LiveFeed {
  values: LatestMap;
  status: CollectorStatus | null;
  conn: ConnState;
  /** Epoch ms of the last data received (WS message or poll). */
  lastData?: number;
  /** Next reconnect attempt (epoch ms) while reconnecting. */
  retryAt?: number;
  error?: string;
}

/**
 * Latest values pushed over `/api/live/ws`. On disconnect it reconnects with exponential backoff and
 * polls `/api/live/latest` + `/api/collector/status` until the socket is back.
 */
export function useLiveFeed(): LiveFeed {
  const [feed, setFeed] = useState<LiveFeed>({ values: new Map(), status: null, conn: 'connecting' });

  useEffect(() => {
    let stopped = false;
    let ws: WebSocket | undefined;
    let attempt = 0;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let pollTimer: ReturnType<typeof setInterval> | undefined;
    let watchdog: ReturnType<typeof setTimeout> | undefined;

    const poll = () => {
      Promise.all([api.latest(), get<CollectorStatus | null>('/collector/status').catch(() => null)])
        .then(([rows, status]) => {
          if (stopped) return;
          setFeed((f) => ({
            ...f,
            values: applyMessage(f.values, { type: 'snapshot', values: rows, status }),
            status: status ?? f.status,
            lastData: Date.now(),
            error: undefined,
          }));
        })
        .catch((e: unknown) => {
          if (!stopped) setFeed((f) => ({ ...f, error: e instanceof Error ? e.message : String(e) }));
        });
    };
    const startPolling = () => {
      if (pollTimer) return;
      poll();
      pollTimer = setInterval(poll, POLL_MS);
    };
    const stopPolling = () => {
      clearInterval(pollTimer);
      pollTimer = undefined;
    };
    const kick = () => {
      clearTimeout(watchdog);
      watchdog = setTimeout(() => ws?.close(), WATCHDOG_MS);
    };

    const connect = () => {
      if (stopped) return;
      let opened = false;
      const sock = new WebSocket(wsUrl());
      ws = sock;
      sock.onopen = () => {
        opened = true;
        kick();
      };
      sock.onmessage = (ev) => {
        kick();
        let msg: LiveMessage;
        try {
          msg = JSON.parse(String(ev.data)) as LiveMessage;
        } catch {
          return;
        }
        if (msg.type !== 'snapshot' && msg.type !== 'update') return;
        if (msg.type === 'snapshot') {
          attempt = 0;
          stopPolling();
        }
        setFeed((f) => ({
          values: applyMessage(f.values, msg),
          status: msg.status ?? f.status,
          conn: 'live',
          lastData: Date.now(),
        }));
      };
      sock.onclose = () => {
        clearTimeout(watchdog);
        if (stopped || ws !== sock) return;
        // A socket that never opened counts as another failed attempt.
        if (!opened) attempt++;
        else attempt = 0;
        const delay = backoffMs(attempt);
        setFeed((f) => ({ ...f, conn: 'reconnecting', retryAt: Date.now() + delay }));
        startPolling();
        retryTimer = setTimeout(connect, delay);
      };
      sock.onerror = () => sock.close();
    };

    connect();
    return () => {
      stopped = true;
      clearTimeout(retryTimer);
      clearTimeout(watchdog);
      stopPolling();
      if (ws) {
        ws.onclose = null;
        ws.close();
      }
    };
  }, []);

  return feed;
}

/** Value of a tag key, or undefined. */
export const val = (m: LatestMap, key: string): number | undefined => m.get(key)?.value;

/** Grid flow in W: positive = import, negative = export (undefined when neither tag has data). */
export function gridFlow(m: LatestMap): number | undefined {
  const imp = val(m, 'grid_import_power');
  const exp = val(m, 'grid_export_power');
  if (imp === undefined && exp === undefined) return undefined;
  return (imp ?? 0) - (exp ?? 0);
}

/** Self-sufficiency % = (consumption − import) / consumption, clamped 0..100. */
export function selfSufficiency(consumption?: number | null, imported?: number | null): number | undefined {
  if (consumption === undefined || consumption === null || imported === undefined || imported === null) return undefined;
  if (!(consumption > 0)) return undefined;
  return Math.max(0, Math.min(100, ((consumption - imported) / consumption) * 100));
}

/** Seconds of dash travel for a flow of `w` watts (faster for more power); 0 = not animated. */
export function flowDuration(w: number | undefined): number {
  const p = Math.abs(w ?? 0);
  if (p < 5) return 0;
  return Math.max(0.35, Math.min(4, 4 / (1 + p / 800)));
}

/** Local midnight (epoch ms) of the day containing `now`. */
export function localMidnight(now: number = Date.now()): number {
  const d = new Date(now);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}
