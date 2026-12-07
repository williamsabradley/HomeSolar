// Unit 6: a user-built dashboard page (/d/:slug). View mode renders the widgets on a responsive
// 12-column grid (one column on phones); edit mode adds drag/resize, an "Add widget" dialog,
// per-widget edit/duplicate/delete and save/cancel with an unsaved-changes guard.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Link, useParams, useSearchParams } from 'react-router-dom';
import { Responsive, WidthProvider, type Layout } from 'react-grid-layout';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';
import type { Dashboard, TimeRange, WidgetDef } from '../api/types';
import { getWidget, WidgetFrame } from '../widgets';
import { refreshWidgets } from '../widgets/lib/data';
import { RangePicker, RefreshPicker } from './DashboardRange';
import {
  applyLayout,
  bottomY,
  dashboardsApi,
  duplicateWidget,
  errText,
  gridLayout,
  moveWidget,
  notifyDashboardsChanged,
  rangeFromOptions,
  rangeFromQuery,
  rangeLabel,
  rangeToOption,
  readingOrder,
  sameDashboard,
  sameRange,
  stackedLayout,
} from './DashboardUtil';
import DashboardWidgetDialog from './DashboardWidgetDialog';
import WidgetBoundary from './DashboardWidgetBoundary';
import './Dashboard.css';

const Grid = WidthProvider(Responsive);
/** Container width (px) below which widgets stack in one column. */
const MOBILE_BP = 700;
const BREAKPOINTS = { lg: MOBILE_BP, xs: 0 };
const COLS = { lg: 12, xs: 1 };

type Draft = Pick<Dashboard, 'title' | 'widgets' | 'options'>;

export default function DashboardPage() {
  const { slug = '' } = useParams();
  // Remount per dashboard so edit state never leaks between pages.
  return <DashboardView key={slug} slug={slug} />;
}

function DashboardView({ slug }: { slug: string }) {
  const { data: loaded, error, loading, setData } = useAsync(() => dashboardsApi.get(slug), [slug]);
  if (!loaded) {
    return (
      <div className="page">
        {error ? (
          <div className="card">
            <h1>Dashboard not found</h1>
            <p className="error">{error}</p>
            <Link to="/dashboards">← All dashboards</Link>
          </div>
        ) : (
          <div className="center muted">{loading ? 'Loading…' : ''}</div>
        )}
      </div>
    );
  }
  return <DashboardEditor dash={loaded} onSaved={setData} />;
}

function DashboardEditor({ dash, onSaved }: { dash: Dashboard; onSaved: (d: Dashboard) => void }) {
  const [params, setParams] = useSearchParams();
  const [draft, setDraft] = useState<Draft | null>(null);
  const [dialog, setDialog] = useState<{ edit?: WidgetDef } | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ text: string; error?: boolean } | null>(null);
  // WidthProvider first renders at 1280 px ('lg'); onBreakpointChange then reports the real breakpoint.
  const [mobile, setMobile] = useState(false);
  const [kiosk, setKiosk] = useState(() => params.get('kiosk') === '1');

  const editing = draft !== null;
  const cur: Draft = draft ?? dash;
  const dirty = draft !== null && !sameDashboard(draft, dash);

  // Range: URL ?from=&to= overrides the saved default (shareable links).
  const urlRange = rangeFromQuery(params);
  const savedRange = rangeFromOptions(cur.options);
  const range: TimeRange = urlRange ?? savedRange;
  const rangeKey = `${range.from}|${range.to}`;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const stableRange = useMemo(() => range, [rangeKey]);
  const refreshS = Number(cur.options.refresh_s ?? 0) || 0;

  const flash = (text: string, isError = false) => setMsg({ text, error: isError });

  // ---- options (range / refresh): staged in edit mode, saved at once in view mode ----
  // Latest saved options, updated optimistically so quick successive changes don't undo each other.
  const savedOpts = useRef(dash.options);
  useEffect(() => {
    savedOpts.current = dash.options;
  }, [dash.options]);
  const setOptions = async (patch: Record<string, unknown>) => {
    if (draft) {
      setDraft({ ...draft, options: { ...draft.options, ...patch } });
      return;
    }
    const options = { ...savedOpts.current, ...patch };
    savedOpts.current = options;
    try {
      onSaved(await dashboardsApi.update(dash.id, { options }));
    } catch (e) {
      flash(`Could not save: ${errText(e)}`, true);
    }
  };
  const clearUrlRange = () => {
    const next = new URLSearchParams(params);
    next.delete('from');
    next.delete('to');
    setParams(next, { replace: true });
  };
  const onRange = (r: TimeRange) => {
    if (urlRange) clearUrlRange();
    if (!sameRange(r, savedRange) || urlRange) void setOptions({ range: rangeToOption(r) });
  };
  const copyLink = () => {
    const u = new URL(window.location.href);
    u.searchParams.set('from', String(range.from));
    u.searchParams.set('to', String(range.to));
    const link = u.toString();
    if (navigator.clipboard && window.isSecureContext) {
      navigator.clipboard.writeText(link).then(
        () => flash('Link copied'),
        () => window.prompt('Copy this link', link),
      );
    } else {
      window.prompt('Copy this link', link);
    }
  };

  // ---- auto-refresh (paused while editing or when the tab is hidden) ----
  useEffect(() => {
    if (!refreshS || editing) return;
    const t = setInterval(() => {
      if (!document.hidden) refreshWidgets();
    }, refreshS * 1000);
    return () => clearInterval(t);
  }, [refreshS, editing]);

  // ---- kiosk / fullscreen ----
  useEffect(() => {
    document.body.classList.toggle('hs-kiosk', kiosk);
    return () => document.body.classList.remove('hs-kiosk');
  }, [kiosk]);
  useEffect(() => {
    const onFs = () => {
      if (!document.fullscreenElement) setKiosk(false);
    };
    document.addEventListener('fullscreenchange', onFs);
    return () => document.removeEventListener('fullscreenchange', onFs);
  }, []);
  const toggleKiosk = () => {
    if (kiosk) {
      setKiosk(false);
      if (document.fullscreenElement) void document.exitFullscreen().catch(() => undefined);
      if (params.get('kiosk')) {
        const next = new URLSearchParams(params);
        next.delete('kiosk');
        setParams(next, { replace: true });
      }
    } else {
      setKiosk(true);
      void document.documentElement.requestFullscreen?.().catch(() => undefined);
    }
  };

  // ---- unsaved-changes guard: page unload and in-app link clicks ----
  useEffect(() => {
    if (!dirty) return;
    const onUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    const onClick = (e: MouseEvent) => {
      const a = (e.target as Element | null)?.closest?.('a[href]');
      if (!a || e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey) return;
      if (a.getAttribute('target') === '_blank') return;
      if (!window.confirm('Discard unsaved changes to this dashboard?')) {
        e.preventDefault();
        e.stopPropagation();
      }
    };
    window.addEventListener('beforeunload', onUnload);
    document.addEventListener('click', onClick, true);
    return () => {
      window.removeEventListener('beforeunload', onUnload);
      document.removeEventListener('click', onClick, true);
    };
  }, [dirty]);

  // ---- edit actions ----
  const startEdit = () => {
    setMsg(null);
    setDraft({ title: dash.title, widgets: dash.widgets, options: dash.options });
  };
  const cancel = () => {
    if (dirty && !window.confirm('Discard unsaved changes?')) return;
    setDraft(null);
  };
  const save = async () => {
    if (!draft) return;
    if (!draft.title.trim()) {
      flash('Title must not be empty', true);
      return;
    }
    setBusy(true);
    try {
      const saved = await dashboardsApi.update(dash.id, { title: draft.title.trim(), widgets: draft.widgets, options: draft.options });
      if (saved.title !== dash.title) notifyDashboardsChanged();
      onSaved(saved);
      setDraft(null);
      flash('Saved');
    } catch (e) {
      flash(`Could not save: ${errText(e)}`, true);
    } finally {
      setBusy(false);
    }
  };
  const setWidgets = useCallback((f: (ws: WidgetDef[]) => WidgetDef[]) => setDraft((d) => (d ? { ...d, widgets: f(d.widgets) } : d)), []);
  const onLayoutDone = useCallback(
    (layout: Layout[]) => {
      if (!mobile) setWidgets((ws) => applyLayout(ws, layout));
    },
    [mobile, setWidgets],
  );
  const removeWidget = (def: WidgetDef) => {
    if (window.confirm(`Remove widget "${def.title || getWidget(def.type)?.label || def.type}"?`)) setWidgets((ws) => ws.filter((w) => w.id !== def.id));
  };
  const saveWidget = (def: WidgetDef) => {
    setWidgets((ws) => (ws.some((w) => w.id === def.id) ? ws.map((w) => (w.id === def.id ? def : w)) : [...ws, { ...def, y: bottomY(ws) }]));
    setDialog(null);
  };

  // Tags for the widget dialog, loaded once editing starts.
  const tags = useAsync(() => (editing ? api.tags() : Promise.resolve(undefined)), [editing]);

  const layouts = useMemo(() => ({ lg: gridLayout(cur.widgets), xs: stackedLayout(cur.widgets) }), [cur.widgets]);
  const canDrag = editing && !mobile;
  // Phones can't drag the grid: widgets get up/down buttons that move them in reading order instead.
  const order = useMemo(() => readingOrder(cur.widgets).map((it) => it.i), [cur.widgets]);

  return (
    <div className={`page hs-dash${editing ? ' editing' : ''}${kiosk ? ' kiosk' : ''}`}>
      <div className="hs-dash-head">
        {editing ? (
          <input className="hs-title-input" aria-label="Dashboard title" value={cur.title} onChange={(e) => setDraft({ ...cur, title: e.target.value })} />
        ) : (
          <h1>{dash.title}</h1>
        )}
        <div className="hs-dash-tools">
          {urlRange && !sameRange(urlRange, savedRange) && (
            <span className="hs-badge" title="The range comes from the link; the dashboard default is unchanged">
              Shared range: {rangeLabel(urlRange)}{' '}
              <button className="link" onClick={clearUrlRange}>
                reset
              </button>
            </span>
          )}
          <RangePicker range={range} onChange={onRange} />
          <RefreshPicker value={refreshS} onChange={(s) => void setOptions({ refresh_s: s })} />
          <button title="Refresh now" onClick={refreshWidgets} aria-label="Refresh now">
            ↻
          </button>
          {!editing && (
            <>
              <button title="Copy a link to this dashboard with the current time range" onClick={copyLink}>
                Share
              </button>
              <button title={kiosk ? 'Exit full screen' : 'Full screen / kiosk'} onClick={toggleKiosk}>
                {kiosk ? 'Exit full screen' : '⛶'}
              </button>
              {!kiosk && (
                <button className="primary" onClick={startEdit}>
                  Edit
                </button>
              )}
            </>
          )}
          {editing && (
            <>
              <button onClick={() => setDialog({})}>+ Add widget</button>
              <button onClick={cancel} disabled={busy}>
                Cancel
              </button>
              <button className="primary" onClick={() => void save()} disabled={busy || !dirty}>
                {busy ? 'Saving…' : 'Save'}
              </button>
            </>
          )}
        </div>
      </div>
      {msg && (
        <div className={`hs-dash-msg${msg.error ? ' error' : ''}`} onClick={() => setMsg(null)}>
          {msg.text}
        </div>
      )}
      {editing && !mobile && cur.widgets.length > 0 && <div className="muted small hs-dash-hint">Drag widgets by their title bar; resize from the bottom-right corner.</div>}
      {editing && mobile && cur.widgets.length > 0 && (
        <div className="muted small hs-dash-hint">Use ↑ ↓ to reorder widgets; resize them on a wider screen.</div>
      )}

      {cur.widgets.length === 0 ? (
        <div className="card hs-empty">
          <h2>This dashboard is empty</h2>
          <p className="muted">Add charts, gauges, stats, tables and more. Each widget shows one or more tags (including virtual tags) over the dashboard's time range.</p>
          {editing ? (
            <button className="primary" onClick={() => setDialog({})}>
              + Add your first widget
            </button>
          ) : (
            <button className="primary" onClick={startEdit}>
              Edit dashboard
            </button>
          )}
        </div>
      ) : (
        <Grid
          className="hs-grid"
          layouts={layouts}
          breakpoints={BREAKPOINTS}
          cols={COLS}
          rowHeight={60}
          margin={[12, 12]}
          containerPadding={[0, 0]}
          isDraggable={canDrag}
          isResizable={canDrag}
          draggableHandle=".hs-frame-head"
          draggableCancel=".hs-frame-actions"
          onBreakpointChange={(bp) => setMobile(bp === 'xs')}
          onDragStop={onLayoutDone}
          onResizeStop={onLayoutDone}
        >
          {cur.widgets.map((def) => (
            <div key={def.id}>
              <WidgetCell
                def={def}
                range={stableRange}
                editing={editing}
                onEdit={() => setDialog({ edit: def })}
                onDuplicate={() => setWidgets((ws) => [...ws, duplicateWidget(ws, def)])}
                onRemove={() => removeWidget(def)}
                onMove={
                  editing && mobile
                    ? {
                        up: order[0] !== def.id ? () => setWidgets((ws) => moveWidget(ws, def.id, -1)) : undefined,
                        down: order[order.length - 1] !== def.id ? () => setWidgets((ws) => moveWidget(ws, def.id, 1)) : undefined,
                      }
                    : undefined
                }
              />
            </div>
          ))}
        </Grid>
      )}

      {dialog && (
        <DashboardWidgetDialog
          initial={dialog.edit}
          widgets={cur.widgets}
          tags={tags.data}
          tagsError={tags.error}
          range={stableRange}
          onSave={saveWidget}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
}

interface WidgetCellProps {
  def: WidgetDef;
  range: TimeRange;
  editing: boolean;
  onEdit: () => void;
  onDuplicate: () => void;
  onRemove: () => void;
  /** Phones: move up/down in reading order (undefined handler = at that end). */
  onMove?: { up?: () => void; down?: () => void };
}

function WidgetCell({ def, range, editing, onEdit, onDuplicate, onRemove, onMove }: WidgetCellProps) {
  const wt = getWidget(def.type);
  const C = wt?.component;
  const actions = editing ? (
    <>
      {onMove && (
        <>
          <button onClick={onMove.up} disabled={!onMove.up} title="Move up" aria-label="Move up">
            ↑
          </button>
          <button onClick={onMove.down} disabled={!onMove.down} title="Move down" aria-label="Move down">
            ↓
          </button>
        </>
      )}
      <button onClick={onEdit} title="Edit widget">
        Edit
      </button>
      <button onClick={onDuplicate} title="Duplicate widget">
        ⧉
      </button>
      <button className="danger" onClick={onRemove} title="Remove widget">
        ✕
      </button>
    </>
  ) : undefined;
  return (
    <WidgetFrame title={def.title || (editing ? (wt?.label ?? def.type) : undefined)} actions={actions} bare={!editing && !def.title}>
      <WidgetBoundary resetKey={JSON.stringify(def)}>{C ? <C def={def} range={range} /> : <div className="hs-state error">Unknown widget type “{def.type}”</div>}</WidgetBoundary>
    </WidgetFrame>
  );
}
