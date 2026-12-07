// Unit 11: virtual (derived) tags. List, create/edit with live validation, delete and backfill.
import { useEffect, useState } from 'react';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';
import VirtualTagsEditor from './VirtualTagsEditor';
import { type BackfillStatus, errMsg, fmtValue, type VirtualTag, virtualsApi } from './VirtualTagsApi';

const CSS = `
.vt-editor { display: flex; flex-direction: column; gap: 0.75rem; margin-bottom: 1rem; }
.vt-fields { display: grid; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); gap: 0.75rem; align-items: end; }
.vt-inline { flex-direction: row; align-items: center; gap: 0.4rem; }
.vt-expr-row { display: grid; grid-template-columns: minmax(0, 2fr) minmax(220px, 1fr); gap: 1rem; }
.vt-expr { display: flex; flex-direction: column; gap: 0.5rem; min-width: 0; }
.vt-code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; resize: vertical; width: 100%; }
.vt-check { min-height: 2.5rem; }
.vt-pointer { margin: 0.3rem 0 0; color: var(--danger); font-size: 0.85rem; white-space: pre; overflow-x: auto; }
.vt-ok { color: var(--battery); font-weight: 600; }
.vt-warn { color: var(--warn); }
.vt-ref { margin-right: 0.4rem; }
.vt-actions { margin: 0; }
.vt-side h3 { font-size: 0.95rem; margin: 0 0 0.4rem; }
.vt-picker { display: flex; flex-direction: column; gap: 0.4rem; }
.vt-picker-list { display: flex; flex-wrap: wrap; gap: 0.3rem; max-height: 220px; overflow-y: auto; }
.vt-chip { padding: 0.15rem 0.45rem; font-size: 0.85rem; }
.vt-help summary { cursor: pointer; color: var(--grid); }
.vt-help-grid { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: 1rem; margin-top: 0.5rem; }
.vt-help td { padding: 0.25rem 0.5rem; }
.vt-examples { padding-left: 1.1rem; margin: 0; display: flex; flex-direction: column; gap: 0.3rem; }
.vt-table code { font-size: 0.85rem; }
.vt-table td.expr { max-width: 420px; overflow-wrap: anywhere; }
@media (max-width: 640px) {
  .vt-table td.expr { max-width: none; }
  .vt-table td.vt-row-actions { display: flex; gap: 1.5rem; padding-top: 0.5rem; font-size: 0; }
  .vt-table td.vt-row-actions button.link { font-size: 0.95rem; }
  .vt-table td.vt-row-actions button.link { min-height: 40px; }
  .vt-progress { width: 100%; }
}
.vt-off { opacity: 0.55; }
.vt-backfill { display: flex; flex-wrap: wrap; gap: 0.6rem; align-items: end; }
.vt-progress { width: 220px; height: 8px; background: var(--panel-2); border-radius: 4px; overflow: hidden; }
.vt-progress > div { height: 100%; background: var(--accent); }
@media (max-width: 900px) { .vt-expr-row, .vt-help-grid { grid-template-columns: 1fr; } }
`;

/** `datetime-local` value for a Date (local time). */
function localInput(d: Date): string {
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
}

function BackfillPanel({ tag, onClose }: { tag: VirtualTag; onClose: () => void }) {
  const [from, setFrom] = useState(() => localInput(new Date(Date.now() - 7 * 86400_000)));
  const [to, setTo] = useState(() => localInput(new Date()));
  const [status, setStatus] = useState<BackfillStatus | undefined>();
  const [err, setErr] = useState<string | undefined>();
  const running = status?.state === 'running';

  useEffect(() => {
    let stop = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = () => {
      virtualsApi
        .backfillStatus(tag.id)
        .then((s) => {
          if (stop) return;
          setStatus(s);
          if (s.state === 'running') timer = setTimeout(poll, 1000);
        })
        .catch((e: unknown) => !stop && setErr(errMsg(e)));
    };
    poll();
    return () => {
      stop = true;
      if (timer) clearTimeout(timer);
    };
    // Re-attach polling whenever a run starts.
  }, [tag.id, running]);

  const start = async () => {
    setErr(undefined);
    const f = new Date(from).getTime();
    const t = new Date(to).getTime();
    if (!Number.isFinite(f) || !Number.isFinite(t) || f >= t) {
      setErr('Pick a start before the end.');
      return;
    }
    if (!window.confirm(`Recompute ${tag.key} from ${new Date(f).toLocaleString()} to ${new Date(t).toLocaleString()}? Its stored values in that range are replaced.`))
      return;
    try {
      await virtualsApi.backfill(tag.id, f, t);
      setStatus({ state: 'running', progress: 0, written: 0 });
    } catch (e) {
      setErr(errMsg(e));
    }
  };

  const pct = Math.round((status?.progress ?? 0) * 100);
  return (
    <div className="card" style={{ marginBottom: '1rem' }}>
      <h2>Backfill history: {tag.key}</h2>
      <p className="muted" style={{ marginTop: 0 }}>
        Recomputes <code>{tag.expression}</code> from the stored raw samples of the tags it uses (matched on identical
        poll timestamps), replaces this tag's values in the range and refreshes the 1m/15m/1h/1d tiers. Only ranges that
        still have raw samples can be recomputed.
      </p>
      <div className="vt-backfill">
        <label>
          From
          <input type="datetime-local" value={from} onChange={(e) => setFrom(e.target.value)} />
        </label>
        <label>
          To
          <input type="datetime-local" value={to} onChange={(e) => setTo(e.target.value)} />
        </label>
        <button className="primary" onClick={start} disabled={running}>
          {running ? 'Running…' : 'Start backfill'}
        </button>
        <button onClick={onClose}>Close</button>
      </div>
      {err && <p className="error">{err}</p>}
      {status && status.state !== 'idle' && (
        <div style={{ marginTop: '0.75rem', display: 'flex', gap: '0.75rem', alignItems: 'center', flexWrap: 'wrap' }}>
          <div className="vt-progress" title={`${pct}%`}>
            <div style={{ width: `${status.state === 'done' ? 100 : pct}%` }} />
          </div>
          <span>
            {status.state === 'running' && `${pct}% ${status.phase ?? ''}`}
            {status.state === 'done' && 'Done'}
            {status.state === 'error' && <span className="error">Failed: {status.error}</span>}
            {status.state === 'interrupted' && <span className="vt-warn">Interrupted (server restarted)</span>}
            {status.written !== undefined && <span className="muted"> — {status.written.toLocaleString()} values written</span>}
            {status.finished_at && <span className="muted"> at {new Date(status.finished_at).toLocaleString()}</span>}
          </span>
        </div>
      )}
    </div>
  );
}

export default function VirtualTagsPage() {
  const list = useAsync(() => virtualsApi.list(), [], 10_000);
  const tags = useAsync(() => api.tags(), []);
  const [editing, setEditing] = useState<VirtualTag | null | undefined>(undefined);
  const [backfill, setBackfill] = useState<VirtualTag | undefined>();
  const [msg, setMsg] = useState<string | undefined>();

  const toggle = async (v: VirtualTag) => {
    setMsg(undefined);
    try {
      await virtualsApi.update(v.id, { enabled: !v.enabled });
      await list.reload();
    } catch (e) {
      setMsg(errMsg(e));
    }
  };

  const remove = async (v: VirtualTag) => {
    if (!window.confirm(`Delete virtual tag ${v.key}? Its stored history is kept until rollover.`)) return;
    setMsg(undefined);
    try {
      await virtualsApi.remove(v.id);
      if (editing?.id === v.id) setEditing(undefined);
      if (backfill?.id === v.id) setBackfill(undefined);
      await Promise.all([list.reload(), tags.reload()]);
    } catch (e) {
      setMsg(errMsg(e));
    }
  };

  const rows = list.data ?? [];
  return (
    <div className="page">
      <style>{CSS}</style>
      <h1>Virtual tags</h1>
      <p className="muted" style={{ marginTop: '-0.5rem' }}>
        Derived values computed by the collector every poll from other tags, e.g. <code>pv1_power * 0.1</code>. They are
        stored like any other tag, so they can be trended, charted and kept at every resolution.
      </p>
      <div className="toolbar">
        <button
          className="primary"
          onClick={() => {
            setEditing(null);
            setBackfill(undefined);
          }}
        >
          New virtual tag
        </button>
        {msg && <span className="error">{msg}</span>}
        {list.error && <span className="error">{list.error}</span>}
      </div>

      {editing !== undefined && (
        <VirtualTagsEditor
          editing={editing}
          tags={tags.data ?? []}
          onCancel={() => setEditing(undefined)}
          onSaved={(v) => {
            setEditing(undefined);
            setMsg(undefined);
            void list.reload();
            void tags.reload();
            setMsg(`Saved ${v.key}. Values appear from the next poll.`);
          }}
        />
      )}
      {backfill && <BackfillPanel key={backfill.id} tag={backfill} onClose={() => setBackfill(undefined)} />}

      <div className="card">
        <table className="vt-table stack-table">
          <thead>
            <tr>
              <th>Key</th>
              <th>Name</th>
              <th>Expression</th>
              <th>Latest</th>
              <th>Enabled</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {rows.map((v) => (
              <tr key={v.id} className={v.enabled ? undefined : 'vt-off'}>
                <td className="stack-head">
                  <code>{v.key}</code>
                </td>
                <td>
                  {v.name}
                  {v.description && <div className="muted">{v.description}</div>}
                </td>
                <td className="expr stack-full" data-label="Expression">
                  <code>{v.expression}</code>
                </td>
                <td data-label="Latest" title={v.latest_ts ? new Date(v.latest_ts).toLocaleString() : 'no value yet'}>
                  <span>{fmtValue(v.latest_value, v.unit)}</span>
                </td>
                <td data-label="Enabled">
                  <input type="checkbox" checked={v.enabled} onChange={() => toggle(v)} aria-label={`Enable ${v.key}`} />
                </td>
                <td className="vt-row-actions" style={{ whiteSpace: 'nowrap' }}>
                  <button
                    className="link"
                    onClick={() => {
                      setEditing(v);
                      setBackfill(undefined);
                    }}
                  >
                    Edit
                  </button>{' '}
                  ·{' '}
                  <button
                    className="link"
                    onClick={() => {
                      setBackfill(v);
                      setEditing(undefined);
                    }}
                  >
                    Backfill
                  </button>{' '}
                  ·{' '}
                  <button className="link" style={{ color: 'var(--danger)' }} onClick={() => remove(v)}>
                    Delete
                  </button>
                </td>
              </tr>
            ))}
            {rows.length === 0 && !list.loading && (
              <tr>
                <td colSpan={6} className="muted">
                  No virtual tags yet.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
