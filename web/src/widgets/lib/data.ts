// Data hooks shared by the widgets: series (abortable), tag metadata (cached), latest values (shared poller).
import { useCallback, useEffect, useRef, useState } from 'react';
import { api, get, qs } from '../../api/client';
import type { Latest, SeriesResponse, Tag, TimeRange } from '../../api/types';
import { clampPoints } from './range';

/** Window event that makes every mounted widget re-fetch its data (keeping old data visible). */
export const REFRESH_EVENT = 'hs:widgets-refresh';

/** Ask all mounted widgets to reload now (used by dashboards' refresh button / auto-refresh). */
export function refreshWidgets(): void {
  window.dispatchEvent(new Event(REFRESH_EVENT));
}

/** GET /api/series, abortable. */
export function fetchSeries(
  tags: string[],
  from: string | number,
  to: string | number,
  points: number,
  signal?: AbortSignal,
): Promise<SeriesResponse> {
  return get<SeriesResponse>(`/series${qs({ tags: tags.join(','), from, to, points: clampPoints(points) })}`, signal);
}

export interface SeriesState {
  data?: SeriesResponse;
  error?: string;
  loading: boolean;
  reload: () => void;
}

/**
 * Fetch /api/series for `tags` over `range` with ~`points` points. In-flight requests are aborted when
 * the inputs change or the component unmounts. `refreshMs` re-fetches periodically (keeps old data
 * visible while reloading). Pass `enabled=false` to skip fetching.
 */
export function useSeries(
  tags: string[],
  range: TimeRange,
  points: number,
  opts: { refreshMs?: number; enabled?: boolean } = {},
): SeriesState {
  const [data, setData] = useState<SeriesResponse | undefined>();
  const [error, setError] = useState<string | undefined>();
  const [loading, setLoading] = useState(false);
  const [tick, setTick] = useState(0);
  const enabled = opts.enabled ?? true;
  const key = `${tags.join(',')}|${range.from}|${range.to}|${clampPoints(points)}`;

  useEffect(() => {
    if (!enabled || tags.length === 0) {
      setData(undefined);
      setError(undefined);
      setLoading(false);
      return;
    }
    const ac = new AbortController();
    setLoading(true);
    fetchSeries(tags, range.from, range.to, points, ac.signal)
      .then((d) => {
        setData(d);
        setError(undefined);
      })
      .catch((e: unknown) => {
        if (ac.signal.aborted) return;
        setError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (!ac.signal.aborted) setLoading(false);
      });
    return () => ac.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, enabled, tick]);

  useEffect(() => {
    if (!opts.refreshMs || !enabled) return;
    const t = setInterval(() => setTick((n) => n + 1), opts.refreshMs);
    return () => clearInterval(t);
  }, [opts.refreshMs, enabled]);

  // Dashboard-driven refresh (auto-refresh interval or the refresh button), see refreshWidgets().
  useEffect(() => {
    if (!enabled) return;
    const f = () => setTick((n) => n + 1);
    window.addEventListener(REFRESH_EVENT, f);
    return () => window.removeEventListener(REFRESH_EVENT, f);
  }, [enabled]);

  return { data, error, loading, reload: () => setTick((n) => n + 1) };
}

// ---- tag metadata (kind, unit, name), fetched once per page load and shared ----

let tagsPromise: Promise<Map<string, Tag>> | undefined;

export function loadTagMeta(force = false): Promise<Map<string, Tag>> {
  if (!tagsPromise || force) {
    tagsPromise = api.tags().then((ts) => new Map(ts.map((t) => [t.key, t])));
    tagsPromise.catch(() => {
      tagsPromise = undefined;
    });
  }
  return tagsPromise;
}

/**
 * Tag metadata keyed by tag key (undefined while loading). When one of `keys` is missing from the
 * cached map (a tag created after page load), the cache is refreshed once for that key set.
 */
export function useTagMeta(keys: string[] = []): Map<string, Tag> | undefined {
  const [meta, setMeta] = useState<Map<string, Tag> | undefined>();
  const refreshed = useRef('');
  const keySig = keys.join(',');
  useEffect(() => {
    let live = true;
    loadTagMeta()
      .then((m) => {
        if (keys.some((k) => !m.has(k)) && refreshed.current !== keySig) {
          refreshed.current = keySig;
          return loadTagMeta(true);
        }
        return m;
      })
      .then((m) => live && setMeta(m))
      .catch(() => live && setMeta(new Map()));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [keySig]);
  return meta;
}

// ---- latest values: one shared poller of /api/live/latest for all mounted widgets ----

interface LatestSnapshot {
  data?: Map<string, Latest>;
  error?: string;
}

const LATEST_MS = 5000;
let latestSnap: LatestSnapshot = {};
const latestSubs = new Set<(s: LatestSnapshot) => void>();
let latestTimer: ReturnType<typeof setInterval> | undefined;

function pollLatest() {
  api
    .latest()
    .then((rows) => {
      latestSnap = { data: new Map(rows.map((r) => [r.key, r])) };
    })
    .catch((e: unknown) => {
      latestSnap = { data: latestSnap.data, error: e instanceof Error ? e.message : String(e) };
    })
    .finally(() => latestSubs.forEach((f) => f(latestSnap)));
}

function refreshLatest() {
  if (latestSubs.size > 0) pollLatest();
}

/** Latest value per tag key, refreshed every 5 s while any widget uses it. */
export function useLatest(): LatestSnapshot & { loading: boolean } {
  const [snap, setSnap] = useState<LatestSnapshot>(latestSnap);
  useEffect(() => {
    // A dashboard refresh also re-polls latest values (same function, so it is registered once).
    window.addEventListener(REFRESH_EVENT, refreshLatest);
    latestSubs.add(setSnap);
    if (!latestTimer) {
      pollLatest();
      latestTimer = setInterval(pollLatest, LATEST_MS);
    }
    return () => {
      latestSubs.delete(setSnap);
      if (latestSubs.size === 0) window.removeEventListener(REFRESH_EVENT, refreshLatest);
      if (latestSubs.size === 0 && latestTimer) {
        clearInterval(latestTimer);
        latestTimer = undefined;
      }
    };
  }, []);
  return { ...snap, loading: !snap.data && !snap.error };
}

/**
 * Width of an element in px (rounded to 50 px to avoid refetch storms while resizing). Returns a
 * callback ref, so measuring starts whenever the element is (re)mounted.
 */
export function useElementWidth<T extends HTMLElement>(): [(el: T | null) => void, number | undefined] {
  const [w, setW] = useState<number | undefined>();
  const ro = useRef<ResizeObserver | null>(null);
  const ref = useCallback((el: T | null) => {
    ro.current?.disconnect();
    ro.current = null;
    if (!el) return;
    const update = () => {
      const width = el.clientWidth;
      if (width > 0) setW(Math.max(50, Math.round(width / 50) * 50));
    };
    update();
    ro.current = new ResizeObserver(update);
    ro.current.observe(el);
  }, []);
  useEffect(() => () => ro.current?.disconnect(), []);
  return [ref, w];
}
