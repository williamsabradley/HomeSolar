// Unit 10: fault banner shown at the top of every page while an unacknowledged warning or fault
// is active. Polls /events/active every 30 s (and right after an acknowledge anywhere).
import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { useAsync } from '../api/hooks';
import { bannerEvents, errMsg, eventsApi, EVENTS_CHANGED, fmtTime, notifyEventsChanged } from '../pages/EventsApi';

const CSS = `
.fault-banner { display: flex; flex-wrap: wrap; align-items: center; gap: 0.5rem 0.75rem; margin: -0.25rem 0 1rem; padding: 0.55rem 0.8rem; border-radius: 8px; border: 1px solid; }
.fault-banner.fault { background: rgba(248, 81, 73, 0.14); border-color: var(--danger); }
.fault-banner.warning { background: rgba(210, 153, 34, 0.14); border-color: var(--warn); }
.fault-banner .fb-icon { font-weight: 700; }
.fault-banner.fault .fb-icon { color: var(--danger); }
.fault-banner.warning .fb-icon { color: var(--warn); }
.fault-banner .fb-text { flex: 1 1 14rem; min-width: 0; overflow-wrap: anywhere; }
.fault-banner .fb-time { color: var(--muted); font-size: 0.85rem; white-space: nowrap; }
.fault-banner .fb-actions { display: flex; gap: 0.5rem; align-items: center; }
.fault-banner .fb-actions a { white-space: nowrap; }
.fault-banner button { padding: 0.25rem 0.7rem; }
@media (max-width: 800px) {
  .fault-banner { margin-top: 0; }
  .fault-banner .fb-actions { width: 100%; justify-content: flex-end; }
}
`;

export default function FaultBanner() {
  const { data, reload, setData } = useAsync(() => eventsApi.active(), [], 30_000);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | undefined>();

  useEffect(() => {
    window.addEventListener(EVENTS_CHANGED, reload);
    return () => window.removeEventListener(EVENTS_CHANGED, reload);
  }, [reload]);

  const shown = bannerEvents(data ?? []);
  if (shown.length === 0) return null;
  const top = shown[0];
  const more = shown.length - 1;

  const ack = async () => {
    setBusy(true);
    setErr(undefined);
    try {
      const ev = await eventsApi.ack(top.id);
      setData((cur) => cur?.map((e) => (e.id === ev.id ? ev : e)));
      notifyEventsChanged();
    } catch (e) {
      setErr(errMsg(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`fault-banner ${top.severity}`} role="alert">
      <style>{CSS}</style>
      <span className="fb-icon">{top.severity === 'fault' ? '⛔ Fault' : '⚠ Warning'}</span>
      <span className="fb-text">
        {top.message}
        {more > 0 && <span className="muted"> (+{more} more)</span>}
        {err && <span className="error"> — {err}</span>}
      </span>
      <span className="fb-time">since {fmtTime(top.ts)}</span>
      <span className="fb-actions">
        <Link to="/events">View</Link>
        <button onClick={ack} disabled={busy}>
          Acknowledge
        </button>
      </span>
    </div>
  );
}
