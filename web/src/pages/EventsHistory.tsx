// Unit 10: filterable, paginated event history.
import { useEffect, useState } from 'react';
import { useAsync } from '../api/hooks';
import {
  type EventRow,
  errMsg,
  eventsApi,
  EVENTS_CHANGED,
  fmtDuration,
  fmtTime,
  isInstant,
  KINDS,
  kindLabel,
  notifyEventsChanged,
  type Severity,
  SEVERITIES,
} from './EventsApi';

const PAGE = 50;

/** ISO string for a `datetime-local` value (local time), or undefined when empty. */
function isoOf(local: string): string | undefined {
  if (!local) return undefined;
  const d = new Date(local);
  return Number.isNaN(d.getTime()) ? undefined : d.toISOString();
}

export function SeverityChip({ severity }: { severity: Severity }) {
  return <span className={`ev-sev ev-${severity}`}>{severity}</span>;
}

function stateCell(e: EventRow) {
  if (isInstant(e)) return <span className="muted">—</span>;
  if (e.active) return <span className="ev-active">active · {fmtDuration(e.ts, Date.now())}</span>;
  return <span className="muted">cleared after {fmtDuration(e.ts, e.cleared_at ?? e.ts)}</span>;
}

export default function EventsHistory() {
  const [sev, setSev] = useState<Severity[]>([]);
  const [kind, setKind] = useState('');
  const [from, setFrom] = useState('');
  const [to, setTo] = useState('');
  const [search, setSearch] = useState('');
  const [q, setQ] = useState('');
  const [activeOnly, setActiveOnly] = useState(false);
  const [offset, setOffset] = useState(0);
  const [err, setErr] = useState<string | undefined>();

  // Any filter change goes back to the first page (set together so only one request runs).
  const filter =
    <T,>(set: (v: T) => void) =>
    (v: T) => {
      set(v);
      setOffset(0);
    };
  // Debounce the search box.
  useEffect(() => {
    const t = setTimeout(() => {
      if (search.trim() === q) return;
      setQ(search.trim());
      setOffset(0);
    }, 300);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [search]);

  const { data, error, loading, reload, setData } = useAsync(
    () =>
      eventsApi.list({
        severity: sev.length ? sev : undefined,
        kind: kind || undefined,
        from: isoOf(from),
        to: isoOf(to),
        q: q || undefined,
        active: activeOnly ? true : undefined,
        limit: PAGE,
        offset,
      }),
    [sev.join(','), kind, from, to, q, activeOnly, offset],
    60_000,
  );
  useEffect(() => {
    window.addEventListener(EVENTS_CHANGED, reload);
    return () => window.removeEventListener(EVENTS_CHANGED, reload);
  }, [reload]);

  const toggle = (s: Severity) => {
    setSev((cur) => (cur.includes(s) ? cur.filter((x) => x !== s) : [...cur, s]));
    setOffset(0);
  };
  const ack = async (id: number) => {
    setErr(undefined);
    try {
      const ev = await eventsApi.ack(id);
      setData((cur) => cur && { ...cur, events: cur.events.map((e) => (e.id === id ? ev : e)) });
      notifyEventsChanged();
    } catch (e) {
      setErr(errMsg(e));
    }
  };
  const reset = () => {
    setSev([]);
    setKind('');
    setFrom('');
    setTo('');
    setSearch('');
    setActiveOnly(false);
    setOffset(0);
  };

  const total = data?.total ?? 0;
  const events = data?.events ?? [];
  return (
    <section className="card">
      <h2>History</h2>
      <div className="toolbar ev-filters">
        <span className="ev-chips" role="group" aria-label="Severity">
          {SEVERITIES.map((s) => (
            <button key={s} className={sev.includes(s) ? `ev-chip on ev-${s}` : 'ev-chip'} aria-pressed={sev.includes(s)} onClick={() => toggle(s)}>
              {s}
            </button>
          ))}
        </span>
        <select value={kind} onChange={(e) => filter(setKind)(e.target.value)} aria-label="Kind">
          <option value="">All kinds</option>
          {KINDS.map((k) => (
            <option key={k.value} value={k.value}>
              {k.label}
            </option>
          ))}
        </select>
        <input type="datetime-local" value={from} onChange={(e) => filter(setFrom)(e.target.value)} aria-label="From" title="From" />
        <span className="muted ev-to">to</span>
        <input type="datetime-local" value={to} onChange={(e) => filter(setTo)(e.target.value)} aria-label="To" title="To" />
        <input type="search" placeholder="Search…" value={search} onChange={(e) => setSearch(e.target.value)} aria-label="Search" />
        <label className="ev-inline">
          <input type="checkbox" checked={activeOnly} onChange={(e) => filter(setActiveOnly)(e.target.checked)} /> Active only
        </label>
        <button className="link" onClick={reset}>
          Reset
        </button>
      </div>
      {(error || err) && <p className="error">{error ?? err}</p>}
      <div className="ev-table-wrap">
        <table className="ev-table ev-cards">
          <thead>
            <tr>
              <th>Time</th>
              <th>Severity</th>
              <th>Kind</th>
              <th>Message</th>
              <th>State</th>
              <th>Ack</th>
            </tr>
          </thead>
          <tbody>
            {events.map((e) => (
              <tr key={e.id}>
                <td className="ev-nowrap" data-label="Time" title={new Date(e.ts).toLocaleString()}>
                  {fmtTime(e.ts)}
                </td>
                <td data-label="Severity">
                  <SeverityChip severity={e.severity} />
                </td>
                <td className="ev-nowrap" data-label="Kind">
                  {kindLabel(e.kind)}
                </td>
                <td className="ev-msg">{e.message}</td>
                <td className="ev-nowrap" data-label="State">
                  {stateCell(e)}
                </td>
                <td className="ev-nowrap">
                  {e.acknowledged_at ? (
                    <span className="muted" title={new Date(e.acknowledged_at).toLocaleString()}>
                      ✓ {e.acknowledged_by ?? ''}
                    </span>
                  ) : e.severity !== 'info' ? (
                    <button className="link" onClick={() => ack(e.id)}>
                      Acknowledge
                    </button>
                  ) : null}
                </td>
              </tr>
            ))}
            {!loading && events.length === 0 && (
              <tr>
                <td colSpan={6} className="muted">
                  No events match.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="toolbar ev-pager">
        <span className="muted">
          {total === 0 ? '0 events' : `${offset + 1}–${Math.min(offset + PAGE, total)} of ${total}`}
        </span>
        <button disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE))}>
          ← Newer
        </button>
        <button disabled={offset + PAGE >= total} onClick={() => setOffset(offset + PAGE)}>
          Older →
        </button>
      </div>
    </section>
  );
}
