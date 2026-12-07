// Unit 6: dashboards list (/dashboards): create, rename, duplicate, delete, reorder (nav order),
// JSON import/export, plus a tab with the widget gallery.
import { type FormEvent, lazy, Suspense, useRef, useState } from 'react';
import { Link, useNavigate, useSearchParams } from 'react-router-dom';
import { useAsync } from '../api/hooks';
import type { Dashboard } from '../api/types';
import { DashboardModal } from './DashboardModal';
import { ago, dashboardsApi, downloadJson, errText, notifyDashboardsChanged } from './DashboardUtil';
import './Dashboard.css';

const Gallery = lazy(() => import('../widgets/Gallery'));

export default function DashboardsPage() {
  const [params, setParams] = useSearchParams();
  const tab = params.get('tab') === 'gallery' ? 'gallery' : 'list';
  return (
    <div className="page">
      <div className="hs-tabs" role="tablist">
        <button role="tab" aria-selected={tab === 'list'} className={tab === 'list' ? 'active' : ''} onClick={() => setParams({}, { replace: true })}>
          Dashboards
        </button>
        <button role="tab" aria-selected={tab === 'gallery'} className={tab === 'gallery' ? 'active' : ''} onClick={() => setParams({ tab: 'gallery' }, { replace: true })}>
          Widget gallery
        </button>
      </div>
      {tab === 'gallery' ? (
        <Suspense fallback={<div className="muted">Loading…</div>}>
          <Gallery />
        </Suspense>
      ) : (
        <DashboardList />
      )}
    </div>
  );
}

type Dialog = { kind: 'create' } | { kind: 'rename'; dash: Dashboard } | null;

function DashboardList() {
  const navigate = useNavigate();
  const { data, error, loading, reload, setData } = useAsync(() => dashboardsApi.list(), []);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ text: string; error?: boolean } | null>(null);
  const [dragId, setDragId] = useState<number | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  const run = async <T,>(f: () => Promise<T>, ok?: (r: T) => string | void): Promise<T | undefined> => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await f();
      const text = ok?.(r);
      if (text) setMsg({ text });
      return r;
    } catch (e) {
      setMsg({ text: errText(e), error: true });
      return undefined;
    } finally {
      setBusy(false);
    }
  };
  const changed = async () => {
    await reload();
    notifyDashboardsChanged();
  };

  const saveOrder = async (list: Dashboard[]) => {
    setData(list); // optimistic
    const r = await run(() => dashboardsApi.order(list.map((d) => d.id)));
    if (r) setData(r);
    else void reload();
    notifyDashboardsChanged();
  };
  const move = (i: number, d: number) => {
    if (!data) return;
    const j = i + d;
    if (j < 0 || j >= data.length) return;
    const next = [...data];
    [next[i], next[j]] = [next[j], next[i]];
    void saveOrder(next);
  };
  const dropOn = (targetId: number) => {
    if (!data || dragId === null || dragId === targetId) return;
    const from = data.findIndex((d) => d.id === dragId);
    const to = data.findIndex((d) => d.id === targetId);
    if (from < 0 || to < 0) return;
    const next = [...data];
    const [item] = next.splice(from, 1);
    next.splice(to, 0, item);
    setDragId(null);
    void saveOrder(next);
  };

  const duplicate = (d: Dashboard) =>
    run(
      () => dashboardsApi.duplicate(d.id),
      (r) => `Created “${r.title}”`,
    ).then((r) => r && changed());
  const remove = (d: Dashboard) => {
    if (!window.confirm(`Delete dashboard “${d.title}” and its ${d.widgets.length} widget(s)? This cannot be undone.`)) return;
    void run(
      () => dashboardsApi.remove(d.id),
      () => `Deleted “${d.title}”`,
    ).then((r) => r && changed());
  };
  const exportOne = (d: Dashboard) => run(() => dashboardsApi.exportJson(d.id)).then((x) => x && downloadJson(`dashboard-${d.slug}.json`, x));
  const importFile = async (f: File) => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(await f.text());
    } catch {
      setMsg({ text: `${f.name} is not valid JSON`, error: true });
      return;
    }
    const r = await run(
      () => dashboardsApi.importJson(parsed),
      (d) => `Imported “${d.title}”`,
    );
    if (r) await changed();
  };

  return (
    <>
      <div className="hs-dash-head">
        <h1>Dashboards</h1>
        <div className="hs-dash-tools">
          <button onClick={() => fileRef.current?.click()} disabled={busy} title="Create a dashboard from an exported JSON file">
            Import JSON
          </button>
          <input
            ref={fileRef}
            type="file"
            accept="application/json,.json"
            hidden
            onChange={(e) => {
              const f = e.target.files?.[0];
              e.target.value = '';
              if (f) void importFile(f);
            }}
          />
          <button className="primary" onClick={() => setDialog({ kind: 'create' })} disabled={busy}>
            + New dashboard
          </button>
        </div>
      </div>
      <p className="muted">Dashboards appear under “Pages” in the menu in this order. Drag cards (or use the arrows) to reorder.</p>
      {msg && (
        <div className={`hs-dash-msg${msg.error ? ' error' : ''}`} onClick={() => setMsg(null)}>
          {msg.text}
        </div>
      )}
      {error && <p className="error">{error}</p>}
      {!data && loading && <p className="muted">Loading…</p>}
      {data && data.length === 0 && (
        <div className="card hs-empty">
          <h2>No dashboards yet</h2>
          <p className="muted">Create a dashboard and fill it with line and bar charts, gauges, stats, heatmaps, tables and energy-flow diagrams, or import one exported from another HomeSolar install.</p>
          <button className="primary" onClick={() => setDialog({ kind: 'create' })}>
            + New dashboard
          </button>
        </div>
      )}
      {data && data.length > 0 && (
        <div className="grid-cards hs-dash-cards">
          {data.map((d, i) => (
            <div
              key={d.id}
              className={`card hs-dash-card${dragId === d.id ? ' dragging' : ''}`}
              draggable
              onDragStart={(e) => {
                setDragId(d.id);
                e.dataTransfer.effectAllowed = 'move';
              }}
              onDragEnd={() => setDragId(null)}
              onDragOver={(e) => {
                if (dragId !== null) e.preventDefault();
              }}
              onDrop={(e) => {
                e.preventDefault();
                dropOn(d.id);
              }}
            >
              <div className="hs-dash-card-head">
                <span className="hs-grip" title="Drag to reorder">
                  ⋮⋮
                </span>
                <Link to={`/d/${d.slug}`} className="hs-dash-card-title" draggable={false}>
                  {d.title}
                </Link>
              </div>
              <div className="muted small">
                /d/{d.slug} · {d.widgets.length} widget{d.widgets.length === 1 ? '' : 's'}
                {d.updated_at && <> · updated {ago(d.updated_at)}</>}
              </div>
              <div className="hs-dash-card-actions">
                <button onClick={() => move(i, -1)} disabled={busy || i === 0} aria-label="Move up" title="Move up">
                  ↑
                </button>
                <button onClick={() => move(i, 1)} disabled={busy || i === data.length - 1} aria-label="Move down" title="Move down">
                  ↓
                </button>
                <button onClick={() => navigate(`/d/${d.slug}`)}>Open</button>
                <button onClick={() => setDialog({ kind: 'rename', dash: d })} disabled={busy}>
                  Rename
                </button>
                <button onClick={() => void duplicate(d)} disabled={busy}>
                  Duplicate
                </button>
                <button onClick={() => void exportOne(d)} disabled={busy} title="Download as JSON">
                  Export
                </button>
                <button className="danger" onClick={() => remove(d)} disabled={busy}>
                  Delete
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
      {dialog && (
        <TitleDialog
          title={dialog.kind === 'create' ? 'New dashboard' : 'Rename dashboard'}
          initial={dialog.kind === 'rename' ? dialog.dash.title : ''}
          submit={dialog.kind === 'create' ? 'Create' : 'Rename'}
          onClose={() => setDialog(null)}
          onSubmit={async (title) => {
            if (dialog.kind === 'create') {
              const d = await dashboardsApi.create(title);
              notifyDashboardsChanged();
              navigate(`/d/${d.slug}`);
            } else {
              await dashboardsApi.update(dialog.dash.id, { title });
              setDialog(null);
              await changed();
            }
          }}
        />
      )}
    </>
  );
}

function TitleDialog({ title, initial, submit, onClose, onSubmit }: { title: string; initial: string; submit: string; onClose: () => void; onSubmit: (t: string) => Promise<void> }) {
  const [value, setValue] = useState(initial);
  const [err, setErr] = useState<string>();
  const [busy, setBusy] = useState(false);
  const go = async (e?: FormEvent) => {
    e?.preventDefault();
    const t = value.trim();
    if (!t) {
      setErr('Enter a title');
      return;
    }
    setBusy(true);
    try {
      await onSubmit(t);
    } catch (x) {
      setErr(errText(x));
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
          <button className="primary" disabled={busy} onClick={() => void go()}>
            {submit}
          </button>
        </>
      }
    >
      <form onSubmit={(e) => void go(e)}>
        <label>
          Title
          <input autoFocus maxLength={100} value={value} onChange={(e) => setValue(e.target.value)} placeholder="e.g. Production, Grid, Inverter health" />
        </label>
        {err && <p className="error">{err}</p>}
      </form>
    </DashboardModal>
  );
}
