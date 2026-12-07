// Unit 10: fault banner shown at the top of every page while an unacknowledged warning or fault
// is active. Polls /events/active every 30 s (and right after an acknowledge anywhere).
import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { useAsync } from '../api/hooks';
import '../pages/Events.css';
import { bannerEvents, errMsg, eventsApi, EVENTS_CHANGED, fmtTime, notifyEventsChanged } from '../pages/EventsApi';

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
