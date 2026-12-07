// Trend explorer (unit 9): multi-tag chart whose resolution follows the zoom (the visible window is
// re-fetched from /api/series with points ≈ chart width, so the storage tier changes automatically),
// window statistics, compare overlay, CSV export, saved trends, shareable URLs, add-to-dashboard.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Link, useSearchParams } from 'react-router-dom';
import type * as echarts from 'echarts';
import EChart from '../components/EChart';
import { api, put } from '../api/client';
import { useAsync } from '../api/hooks';
import type { Dashboard, Series, TimeRange, WidgetDef } from '../api/types';
import { useElementWidth, useSeries } from '../widgets/lib/data';
import { formatKWh, formatValue } from '../widgets/lib/format';
import { seriesColors } from '../widgets/lib/palette';
import { mergeDetail, type TimeWindow } from '../widgets/lib/series';
import { clampPoints } from '../widgets/lib/range';
import { DashboardModal } from './DashboardModal';
import { bottomY, newWidgetId } from './DashboardUtil';
import {
  buildConfig,
  COMPARE_MODES,
  compareShift,
  decodeUrlState,
  encodeUrlState,
  exportUrl,
  followRange,
  fromLocalInput,
  isFollowing,
  lineWidget,
  normaliseConfig,
  PRESETS,
  rangeMs,
  rangePreset,
  refreshMsFor,
  shiftRange,
  tierLabel,
  toLocalInput,
  trendsApi,
  type CompareMode,
  type SavedTrend,
  type StatsResponse,
  type TrendTag,
  newTrendTag,
} from './TrendsApi';
import { trendOption } from './TrendsChart';
import { TrendsSeriesList, TrendsTagPicker } from './TrendsTagPicker';
import './Dashboard.css';
import './Trends.css';

const DEFAULT_TAGS = ['pv_power', 'load_power'];
const DEFAULT_RANGE: TimeRange = { from: 'now-24h', to: 'now' };
const COMPARE_LABEL: Record<CompareMode, string> = { off: '', day: '−1 day', week: '−1 week', month: '−1 month' };

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export default function TrendsPage() {
  const [params, setParams] = useSearchParams();
  // URL state is read once; afterwards the page state is written back to the URL.
  const init = useMemo(() => decodeUrlState(params), []); // eslint-disable-line react-hooks/exhaustive-deps
  const [tags, setTags] = useState<TrendTag[]>(init.tags ?? DEFAULT_TAGS.map(newTrendTag));
  const [range, setRangeRaw] = useState<TimeRange>(init.range ?? DEFAULT_RANGE);
  const [compare, setCompare] = useState<CompareMode>(init.compare ?? 'off');
  const [trendId, setTrendId] = useState<number | undefined>(init.trend);
  const [msg, setMsg] = useState<{ text: string; error?: boolean; link?: string } | undefined>();
  const [dialog, setDialog] = useState<'save-as' | 'rename' | 'dashboard' | 'custom' | undefined>();

  const tagList = useAsync(() => api.tags(), []);
  const meta = useMemo(() => (tagList.data ? new Map(tagList.data.map((t) => [t.key, t])) : undefined), [tagList.data]);
  const saved = useAsync(() => trendsApi.list(), []);
  const current = saved.data?.find((t) => t.id === trendId);

  // Load a saved trend given only by id in the URL.
  useEffect(() => {
    if (init.trend === undefined || init.tags) return;
    trendsApi
      .get(init.trend)
      .then((t) => applyTrend(t))
      .catch((e: unknown) => setMsg({ text: `Could not load trend: ${errText(e)}`, error: true }));
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    setParams(encodeUrlState({ tags, range, compare, trend: trendId }), { replace: true });
  }, [tags, range, compare, trendId, setParams]);

  const applyTrend = (t: SavedTrend) => {
    const c = normaliseConfig(t.config);
    setTags(c.tags);
    setRangeRaw(c.range);
    setCompare(c.compare);
    setTrendId(t.id);
  };

  // 'all' needs the oldest stored timestamp.
  const needOldest = range.from === 'all';
  const tiers = useAsync(() => (needOldest ? trendsApi.tiers() : Promise.resolve(undefined)), [needOldest]);
  const oldest = useMemo(() => {
    const os = (tiers.data ?? []).map((t) => t.oldest).filter((o): o is number => o !== null);
    return os.length ? Math.min(...os) : undefined;
  }, [tiers.data]);
  const fetchRange: TimeRange | undefined = needOldest ? (tiers.data ? { from: oldest ?? 'now-1y', to: range.to } : undefined) : range;

  // Only tags that exist are fetched (a shared link may name a deleted tag).
  const keys = useMemo(() => tags.map((t) => t.key).filter((k) => !meta || meta.has(k)), [tags, meta]);
  // Saved configs and dashboard widgets only get the existing tags (the API rejects unknown keys).
  const liveTags = useMemo(() => tags.filter((t) => keys.includes(t.key)), [tags, keys]);
  const colors = useMemo(() => {
    const over: Record<string, string> = {};
    for (const t of tags) if (t.color) over[t.key] = t.color;
    return seriesColors(
      tags.map((t) => t.key),
      over,
    );
  }, [tags]);

  const [boxRef, width] = useElementWidth<HTMLDivElement>();
  const points = clampPoints(width ?? 1000);
  // Phones: tighter axes, bigger slider handle.
  const compact = width !== undefined && width < 600;
  const [pickerOpen, setPickerOpen] = useState(false);
  const following = isFollowing(range);
  const approxSpan = useMemo(() => {
    const r = rangeMs(range, Date.now(), oldest);
    return r.to - r.from;
  }, [range, oldest]);
  const refreshMs = following ? refreshMsFor(approxSpan) : undefined;
  const ready = width !== undefined && fetchRange !== undefined && keys.length > 0 && meta !== undefined;
  const overview = useSeries(keys, fetchRange ?? DEFAULT_RANGE, points, { enabled: ready, refreshMs });
  const extent: TimeWindow | null = overview.data ? { from: overview.data.from, to: overview.data.to } : null;

  // ---- zoom: `zoomRef` follows the slider immediately, `zoom` (debounced) drives the refetch ----
  const [zoom, setZoom] = useState<TimeWindow | null>(null);
  const zoomRef = useRef<TimeWindow | null>(null);
  const extentRef = useRef<TimeWindow | null>(null);
  extentRef.current = extent;
  const timer = useRef<ReturnType<typeof setTimeout>>();
  const legendSel = useRef<Record<string, boolean>>({});
  const resetZoom = useCallback(() => {
    clearTimeout(timer.current);
    zoomRef.current = null;
    setZoom(null);
  }, []);
  const rangeKey = `${range.from}|${range.to}|${keys.join()}`;
  useEffect(resetZoom, [rangeKey, resetZoom]);
  useEffect(() => () => clearTimeout(timer.current), []);

  const setRange = (r: TimeRange) => {
    setRangeRaw(r);
    setMsg(undefined);
  };

  const onInit = useCallback((c: echarts.ECharts) => {
    c.on('legendselectchanged', (p: unknown) => {
      legendSel.current = { ...(p as { selected: Record<string, boolean> }).selected };
    });
    c.on('datazoom', () => {
      const ext = extentRef.current;
      if (!ext) return;
      const dz = (c.getOption() as { dataZoom?: { start?: number; end?: number }[] }).dataZoom?.[0];
      const start = dz?.start ?? 0;
      const end = dz?.end ?? 100;
      const span = ext.to - ext.from;
      const win = start <= 0.01 && end >= 99.99 ? null : { from: Math.round(ext.from + (span * start) / 100), to: Math.round(ext.from + (span * end) / 100) };
      zoomRef.current = win;
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setZoom(win), 300);
    });
  }, []);

  const detail = useSeries(keys, zoom ?? DEFAULT_RANGE, points, { enabled: ready && zoom !== null });
  const shown = zoom && detail.data ? detail.data : overview.data;
  const series = useMemo(() => mergeDetail(overview.data?.series ?? [], zoom ? detail.data?.series : undefined, zoom), [overview.data, detail.data, zoom]);
  const win: TimeWindow | null = zoom ?? extent;

  // ---- compare overlay: the same window one day/week/month earlier, shifted onto this axis ----
  const shift = win && compare !== 'off' ? compareShift(compare, win.from) : 0;
  const cmpRange = win ? { from: win.from - shift, to: win.to - shift } : DEFAULT_RANGE;
  const cmp = useSeries(keys, cmpRange, points, { enabled: ready && compare !== 'off' && win !== null });
  const cmpSeries: Series[] = useMemo(
    () => (compare === 'off' || !cmp.data ? [] : cmp.data.series.map((s) => ({ ...s, points: s.points.map((p) => [p[0] + shift, p[1], p[2], p[3]] as Series['points'][number]) }))),
    [cmp.data, compare, shift],
  );

  // ---- stats for the visible window ----
  const [stats, setStats] = useState<{ data?: StatsResponse; error?: string }>({});
  const statsKey = win ? `${keys.join()}|${win.from}|${win.to}` : '';
  useEffect(() => {
    if (!win || keys.length === 0) {
      setStats({});
      return;
    }
    const ac = new AbortController();
    trendsApi
      .stats(keys, win.from, win.to, ac.signal)
      .then((d) => setStats({ data: d }))
      .catch((e: unknown) => !ac.signal.aborted && setStats((s) => ({ data: s.data, error: errText(e) })));
    return () => ac.abort();
  }, [statsKey]); // eslint-disable-line react-hooks/exhaustive-deps

  const option = useMemo(() => {
    if (!extent) return {};
    return trendOption({
      series,
      compare: cmpSeries,
      compareLabel: COMPARE_LABEL[compare],
      tags,
      colors,
      extent,
      zoom: zoomRef.current ?? zoom,
      bucketS: shown?.bucket_s ?? 0,
      legendSelected: legendSel.current,
      compact,
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [series, cmpSeries, tags, colors, extent?.from, extent?.to, zoom, shown?.bucket_s, compare, compact]);

  // ---- actions ----
  const preset = rangePreset(range);
  const now = Date.now();
  const winMs = win ?? rangeMs(range, now, oldest);
  const shareUrl = () => {
    // Share the absolute visible window when zoomed, otherwise the (possibly relative) range.
    const r = zoom ? { from: zoom.from, to: zoom.to } : range;
    const p = encodeUrlState({ tags, range: r, compare, trend: undefined });
    return `${window.location.origin}/trends?${p.toString()}`;
  };
  const copyLink = async () => {
    const url = shareUrl();
    try {
      await navigator.clipboard.writeText(url);
      setMsg({ text: 'Link copied to the clipboard.' });
    } catch {
      window.prompt('Copy this link:', url);
    }
  };
  const toggleFollow = () => {
    if (following) {
      const r = rangeMs(range, Date.now(), oldest);
      setRange({ from: Math.round(r.from), to: Math.round(r.to) });
    } else {
      setRange(followRange(winMs.to - winMs.from));
    }
  };
  const step = (dir: -1 | 1) => {
    const base: TimeRange = zoom ? { from: zoom.from, to: zoom.to } : range;
    setRange(shiftRange(base, dir, Date.now(), oldest));
  };
  const zoomOut = () => {
    const span = winMs.to - winMs.from;
    const mid = (winMs.from + winMs.to) / 2;
    const to = Math.min(Date.now(), mid + span);
    setRange(to >= Date.now() - 1000 ? followRange(span * 2) : { from: Math.round(mid - span), to: Math.round(to) });
  };

  const saveCurrent = async () => {
    if (!current) return setDialog('save-as');
    try {
      await trendsApi.update(current.id, { config: buildConfig(liveTags, range, compare) });
      await saved.reload();
      setMsg({ text: `Saved "${current.name}".` });
    } catch (e) {
      setMsg({ text: errText(e), error: true });
    }
  };
  const deleteCurrent = async () => {
    if (!current || !window.confirm(`Delete the saved trend "${current.name}"?`)) return;
    try {
      await trendsApi.remove(current.id);
      setTrendId(undefined);
      await saved.reload();
      setMsg({ text: `Deleted "${current.name}".` });
    } catch (e) {
      setMsg({ text: errText(e), error: true });
    }
  };

  const anyBand = tags.some((t) => t.show_minmax);
  const csvHref = win && keys.length ? exportUrl(keys, win.from, win.to, shown?.tier, anyBand) : undefined;
  const loading = overview.loading || detail.loading || cmp.loading;
  const err = overview.error ?? detail.error ?? cmp.error;
  const empty = series.length > 0 && series.every((s) => s.points.length === 0);
  const unknown = meta ? tags.filter((t) => !meta.has(t.key)).map((t) => t.key) : [];

  return (
    <div className="page trends">
      <div className="tr-head">
        <h1>Trends</h1>
        <div className="toolbar tr-saved">
          <select
            value={trendId ?? ''}
            onChange={(e) => {
              const t = saved.data?.find((x) => x.id === Number(e.target.value));
              if (t) applyTrend(t);
              else setTrendId(undefined);
            }}
            aria-label="Saved trends"
          >
            <option value="">{saved.data?.length ? 'Saved trends…' : 'No saved trends'}</option>
            {saved.data?.map((t) => (
              <option key={t.id} value={t.id}>
                {t.name}
              </option>
            ))}
          </select>
          <button onClick={saveCurrent} disabled={liveTags.length === 0} title={current ? `Overwrite "${current.name}"` : 'Save as a new trend'}>
            Save
          </button>
          <button onClick={() => setDialog('save-as')} disabled={liveTags.length === 0}>
            Save as…
          </button>
          <button onClick={() => setDialog('rename')} disabled={!current}>
            Rename
          </button>
          <button className="danger" onClick={deleteCurrent} disabled={!current}>
            Delete
          </button>
          <span className="tr-sep" />
          <button onClick={copyLink} title="Copy a link to this view">
            Share
          </button>
          <a className={`tr-button${csvHref ? '' : ' disabled'}`} href={csvHref} download title={`CSV of the visible window${shown ? ` (${shown.tier} rows)` : ''}`}>
            Export CSV
          </a>
          <button onClick={() => setDialog('dashboard')} disabled={keys.length === 0}>
            Add to dashboard
          </button>
        </div>
      </div>
      {msg && (
        <div className={msg.error ? 'error tr-msg' : 'muted tr-msg'}>
          {msg.text} {msg.link && <Link to={msg.link}>Open dashboard</Link>}
        </div>
      )}

      <div className="tr-layout">
        {/* On phones the picker is a full-screen sheet opened by the "Tags" button. */}
        <aside className={`card tr-side${pickerOpen ? ' open' : ''}`} aria-label="Tag picker">
          <div className="tr-sheet-head">
            <h2>Tags</h2>
            <button className="primary" onClick={() => setPickerOpen(false)}>
              Done
            </button>
          </div>
          <TrendsTagPicker tags={tagList.data} error={tagList.error} selected={tags} colors={colors} onChange={setTags} />
        </aside>
        <div className="tr-main">
          <button className="tr-tags-btn" onClick={() => setPickerOpen(true)}>
            Tags ({tags.length}) ▾
          </button>
          <div className="toolbar tr-range">
            <div className="tr-presets" role="group" aria-label="Time range">
              {PRESETS.map((p) => (
                <button key={p} className={preset === p ? 'active' : undefined} onClick={() => setRange({ from: p === 'all' ? 'all' : `now-${p}`, to: 'now' })}>
                  {p}
                </button>
              ))}
              <button className={!preset ? 'active' : undefined} onClick={() => setDialog('custom')} title="Absolute time range">
                Custom…
              </button>
            </div>
            <button onClick={() => step(-1)} title="Previous period" aria-label="Previous period">
              ◀
            </button>
            <button onClick={() => step(1)} disabled={following && !zoom} title="Next period" aria-label="Next period">
              ▶
            </button>
            <button onClick={zoomOut} title="Zoom out (double the span)">
              −
            </button>
            <button className={following ? 'active' : undefined} onClick={toggleFollow} title={following ? `Following now (refresh every ${Math.round((refreshMs ?? 0) / 1000)} s); click to freeze` : 'Follow now with auto-refresh'}>
              {following ? '● Live' : 'Now'}
            </button>
            <label className="tr-inline">
              Compare
              <select value={compare} onChange={(e) => setCompare(e.target.value as CompareMode)}>
                {COMPARE_MODES.map((m) => (
                  <option key={m} value={m}>
                    {m === 'off' ? 'off' : `previous ${m}`}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="card tr-chart-card">
            <div className="tr-chart-head">
              <span className="muted tr-small">{win ? `${fmtDateTime(win.from)} → ${fmtDateTime(win.to)}` : ''}</span>
              <span className="tr-badges">
                {loading && shown && <span className="hs-badge">loading…</span>}
                {shown && (
                  <span className="hs-badge tr-tier" title={`Storage tier "${shown.tier}", ${shown.bucket_s} s buckets. Zoom in for finer data.`}>
                    {tierLabel(shown.tier, shown.bucket_s)}
                  </span>
                )}
                {zoom && (
                  <button className="tr-pill" onClick={resetZoom}>
                    Reset zoom
                  </button>
                )}
              </span>
            </div>
            <div className="tr-chart" ref={boxRef}>
              {keys.length === 0 ? (
                <div className="center muted">Pick one or more tags on the left.</div>
              ) : (
                <EChart option={option} onInit={onInit} />
              )}
              {keys.length > 0 && !overview.data && !err && <div className="tr-chart-state muted">Loading…</div>}
              {keys.length > 0 && overview.data && empty && <div className="tr-chart-state muted">No data in this range.</div>}
            </div>
            {err && <div className="error">{err}</div>}
            {unknown.length > 0 && <div className="error tr-small">Unknown tags ignored: {unknown.join(', ')}</div>}
          </div>

          <div className="card tr-card">
            <TrendsSeriesList selected={tags} meta={meta} colors={colors} onChange={setTags} />
          </div>

          <div className="card tr-card">
            <StatsTable stats={stats.data} error={stats.error} colors={colors} />
          </div>
        </div>
      </div>

      {(dialog === 'save-as' || dialog === 'rename') && (
        <NameDialog
          title={dialog === 'rename' ? 'Rename trend' : 'Save trend'}
          initial={dialog === 'rename' ? (current?.name ?? '') : current ? `${current.name} (copy)` : defaultName(tags, meta)}
          submit={dialog === 'rename' ? 'Rename' : 'Save'}
          onClose={() => setDialog(undefined)}
          onSubmit={async (name) => {
            const t = dialog === 'rename' && current ? await trendsApi.update(current.id, { name }) : await trendsApi.create(name, buildConfig(liveTags, range, compare));
            setTrendId(t.id);
            await saved.reload();
            setMsg({ text: `Saved "${t.name}".` });
            setDialog(undefined);
          }}
        />
      )}
      {dialog === 'custom' && (
        <CustomRangeDialog
          from={winMs.from}
          to={winMs.to}
          onClose={() => setDialog(undefined)}
          onApply={(r) => {
            setRange(r);
            setDialog(undefined);
          }}
        />
      )}
      {dialog === 'dashboard' && (
        <AddToDashboardDialog
          title={current?.name ?? defaultName(tags, meta)}
          widget={() => lineWidget(liveTags, range, oldest)}
          onClose={() => setDialog(undefined)}
          onDone={(d) => {
            setDialog(undefined);
            setMsg({ text: `Added a line chart to "${d.title}".`, link: `/d/${d.slug}` });
          }}
        />
      )}
    </div>
  );
}

function fmtDateTime(ms: number): string {
  return toLocalInput(ms).replace('T', ' ');
}

function defaultName(tags: TrendTag[], meta: Map<string, { name: string }> | undefined): string {
  const names = tags.slice(0, 3).map((t) => meta?.get(t.key)?.name ?? t.key);
  return (names.join(', ') + (tags.length > 3 ? ', …' : '')).slice(0, 100) || 'Trend';
}

function StatsTable({ stats, error, colors }: { stats?: StatsResponse; error?: string; colors: Record<string, string> }) {
  if (error && !stats) return <div className="error">{error}</div>;
  if (!stats) return <div className="muted">Statistics…</div>;
  const v = (x: number | null, unit: string) => formatValue(x, unit);
  return (
    <div className="tr-stats">
      <div className="tr-stats-head">
        <h2>Visible window</h2>
        <span className="muted tr-small">
          from {stats.tier === 'raw' ? 'raw samples' : `${stats.tier} aggregates`}
          {error && <span className="error"> · {error}</span>}
        </span>
      </div>
      <div className="tr-table-wrap">
        <table>
          <thead>
            <tr>
              <th>Tag</th>
              <th>Min</th>
              <th>Max</th>
              <th>Avg</th>
              <th>First</th>
              <th>Last</th>
              <th>Δ</th>
              <th title="Time integral of power tags">Energy</th>
              <th title="Raw samples covered">Samples</th>
            </tr>
          </thead>
          <tbody>
            {stats.stats.map((s) => (
              <tr key={s.key}>
                <td>
                  <span className="tr-dot" style={{ background: colors[s.key] }} /> {s.name} <span className="muted tr-small">{s.unit}</span>
                </td>
                <td>{v(s.min, s.unit)}</td>
                <td>{v(s.max, s.unit)}</td>
                <td>{v(s.avg, s.unit)}</td>
                <td>{v(s.first, s.unit)}</td>
                <td>{v(s.last, s.unit)}</td>
                <td>{v(s.delta, s.unit)}</td>
                <td>{s.integral_kwh === null ? '–' : formatKWh(s.integral_kwh)}</td>
                <td>{s.count.toLocaleString()}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function NameDialog({ title, initial, submit, onClose, onSubmit }: { title: string; initial: string; submit: string; onClose: () => void; onSubmit: (name: string) => Promise<void> }) {
  const [name, setName] = useState(initial);
  const [error, setError] = useState<string | undefined>();
  const [busy, setBusy] = useState(false);
  const go = async () => {
    setBusy(true);
    try {
      await onSubmit(name.trim());
    } catch (e) {
      setError(errText(e));
      setBusy(false);
    }
  };
  return (
    <DashboardModal
      title={title}
      onClose={onClose}
      footer={
        <>
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={busy || !name.trim()} onClick={go}>
            {submit}
          </button>
        </>
      }
    >
      <label>
        Name
        <input autoFocus value={name} maxLength={100} onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && name.trim() && go()} />
      </label>
      {error && <div className="error">{error}</div>}
    </DashboardModal>
  );
}

function CustomRangeDialog({ from, to, onClose, onApply }: { from: number; to: number; onClose: () => void; onApply: (r: TimeRange) => void }) {
  const [f, setF] = useState(toLocalInput(from));
  const [t, setT] = useState(toLocalInput(to));
  const fm = fromLocalInput(f);
  const tm = fromLocalInput(t);
  const ok = fm !== undefined && tm !== undefined && tm > fm;
  return (
    <DashboardModal
      title="Custom range"
      onClose={onClose}
      footer={
        <>
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={!ok} onClick={() => ok && onApply({ from: fm, to: tm })}>
            Apply
          </button>
        </>
      }
    >
      <div className="tr-dlg-grid">
        <label>
          From
          <input type="datetime-local" value={f} onChange={(e) => setF(e.target.value)} />
        </label>
        <label>
          To
          <input type="datetime-local" value={t} onChange={(e) => setT(e.target.value)} />
        </label>
      </div>
      {!ok && <div className="error tr-small">"To" must be after "From".</div>}
    </DashboardModal>
  );
}

function AddToDashboardDialog({ title, widget, onClose, onDone }: { title: string; widget: () => Omit<WidgetDef, 'id' | 'x' | 'y' | 'title'>; onClose: () => void; onDone: (d: Dashboard) => void }) {
  const boards = useAsync(() => api.dashboards(), []);
  const [id, setId] = useState<number | undefined>();
  const [name, setName] = useState(title);
  const [error, setError] = useState<string | undefined>();
  const [busy, setBusy] = useState(false);
  const target = boards.data?.find((d) => d.id === id) ?? boards.data?.[0];
  const go = async () => {
    if (!target) return;
    setBusy(true);
    try {
      // Re-read the dashboard so a concurrent edit is not overwritten with a stale list.
      const fresh = (await api.dashboards()).find((d) => d.id === target.id) ?? target;
      const w: WidgetDef = { ...widget(), id: newWidgetId(fresh.widgets), title: name.trim(), x: 0, y: bottomY(fresh.widgets) };
      const d = await put<Dashboard>(`/dashboards/${fresh.id}`, { widgets: [...fresh.widgets, w] });
      onDone(d);
    } catch (e) {
      setError(errText(e));
      setBusy(false);
    }
  };
  return (
    <DashboardModal
      title="Add to dashboard"
      onClose={onClose}
      footer={
        <>
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={busy || !target} onClick={go}>
            Add
          </button>
        </>
      }
    >
      <div className="tr-dlg-grid">
        <label>
          Dashboard
          <select value={target?.id ?? ''} onChange={(e) => setId(Number(e.target.value))}>
            {boards.data?.map((d) => (
              <option key={d.id} value={d.id}>
                {d.title}
              </option>
            ))}
          </select>
        </label>
        <label>
          Widget title
          <input value={name} maxLength={100} onChange={(e) => setName(e.target.value)} />
        </label>
      </div>
      {boards.data?.length === 0 && <div className="muted">No dashboards yet: create one on the Dashboards page.</div>}
      {(error ?? boards.error) && <div className="error">{error ?? boards.error}</div>}
      <p className="muted tr-small">A full-width line chart with these tags, colors and time range is appended at the bottom.</p>
    </DashboardModal>
  );
}
