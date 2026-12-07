// Unit 10: events, inverter faults & alerts. Active alerts, per-day timeline, history, rules.
import { useEffect, useMemo, useState } from 'react';
import EChart from '../components/EChart';
import { useAsync } from '../api/hooks';
import {
  type DayCounts,
  type EventRow,
  errMsg,
  eventsApi,
  EVENTS_CHANGED,
  fmtDuration,
  fmtTime,
  kindLabel,
  notifyEventsChanged,
} from './EventsApi';
import EventsHistory, { SeverityChip } from './EventsHistory';
import EventsRules from './EventsRules';

const CSS = `
.ev-page { display: flex; flex-direction: column; gap: 1rem; }
.ev-head { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 0.5rem; margin-bottom: 0.75rem; }
.ev-head h2 { margin: 0; }
.ev-tiles { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 0.75rem; }
.ev-tile { background: var(--panel); border: 1px solid var(--border); border-radius: 10px; padding: 0.7rem 0.9rem; }
.ev-tile .n { font-size: 1.5rem; font-weight: 600; }
.ev-tile .l { color: var(--muted); font-size: 0.85rem; }
.ev-sev { display: inline-block; padding: 0.05rem 0.5rem; border-radius: 999px; font-size: 0.8rem; border: 1px solid var(--border); text-transform: capitalize; }
.ev-sev.ev-fault { color: var(--danger); border-color: var(--danger); }
.ev-sev.ev-warning { color: var(--warn); border-color: var(--warn); }
.ev-sev.ev-info { color: var(--grid); border-color: var(--grid); }
.ev-chips { display: inline-flex; gap: 0.3rem; }
.ev-chip { padding: 0.25rem 0.7rem; border-radius: 999px; text-transform: capitalize; }
.ev-chip.on.ev-fault { border-color: var(--danger); color: var(--danger); }
.ev-chip.on.ev-warning { border-color: var(--warn); color: var(--warn); }
.ev-chip.on.ev-info { border-color: var(--grid); color: var(--grid); }
.ev-active-list { display: flex; flex-direction: column; gap: 0.5rem; }
.ev-alert { display: flex; flex-wrap: wrap; align-items: center; gap: 0.4rem 0.75rem; padding: 0.55rem 0.7rem; border: 1px solid var(--border); border-left-width: 4px; border-radius: 8px; background: var(--panel-2); }
.ev-alert.ev-fault { border-left-color: var(--danger); }
.ev-alert.ev-warning { border-left-color: var(--warn); }
.ev-alert.ev-info { border-left-color: var(--grid); }
.ev-alert .msg { flex: 1 1 16rem; min-width: 0; overflow-wrap: anywhere; }
.ev-alert .meta { color: var(--muted); font-size: 0.85rem; }
.ev-active { color: var(--warn); }
.ev-table-wrap { overflow-x: auto; }
.ev-table td { vertical-align: top; }
.ev-msg { min-width: 14rem; overflow-wrap: anywhere; }
.ev-nowrap { white-space: nowrap; }
.ev-off { opacity: 0.55; }
.ev-inline { flex-direction: row; align-items: center; gap: 0.35rem; }
.ev-pager { margin: 0.75rem 0 0; }
.ev-rule-form { display: flex; flex-direction: column; gap: 0.5rem; margin-bottom: 1rem; padding: 0.75rem; border: 1px solid var(--border); border-radius: 8px; }
.ev-rule-fields { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 0.75rem; align-items: end; }
.ev-rule-fields .ev-rule-msg { grid-column: span 2; }
.ev-hint { margin: 0; font-size: 0.85rem; }
.ev-chart { height: 220px; }
@media (max-width: 800px) {
  .ev-rule-fields .ev-rule-msg { grid-column: auto; }
  .ev-filters input[type='datetime-local'] { flex: 1 1 11rem; }
}
`;

function ActiveAlerts({ events, onAck, onAckAll }: { events: EventRow[]; onAck: (id: number) => void; onAckAll: () => void }) {
  const unacked = events.filter((e) => !e.acknowledged_at).length;
  return (
    <section className="card">
      <div className="ev-head">
        <h2>Active alerts ({events.length})</h2>
        {unacked > 0 && <button onClick={onAckAll}>Acknowledge all</button>}
      </div>
      {events.length === 0 ? (
        <p className="muted">No active alerts. ✓</p>
      ) : (
        <div className="ev-active-list">
          {events.map((e) => (
            <div key={e.id} className={`ev-alert ev-${e.severity}`}>
              <SeverityChip severity={e.severity} />
              <span className="msg">{e.message}</span>
              <span className="meta">
                {kindLabel(e.kind)} · since {fmtTime(e.ts)} ({fmtDuration(e.ts, Date.now())})
              </span>
              {e.acknowledged_at ? (
                <span className="meta">✓ acknowledged{e.acknowledged_by ? ` by ${e.acknowledged_by}` : ''}</span>
              ) : (
                <button onClick={() => onAck(e.id)}>Acknowledge</button>
              )}
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

const SERIES: { key: 'fault' | 'warning' | 'info'; name: string; color: string }[] = [
  { key: 'fault', name: 'Fault', color: '#f85149' },
  { key: 'warning', name: 'Warning', color: '#d29922' },
  { key: 'info', name: 'Info', color: '#58a6ff' },
];

function Timeline({ days }: { days: DayCounts[] }) {
  const option = useMemo(
    () => ({
      grid: { left: 36, right: 12, top: 32, bottom: 28 },
      legend: { top: 0, textStyle: { color: '#8b98a5' } },
      tooltip: { trigger: 'axis', axisPointer: { type: 'shadow' } },
      xAxis: {
        type: 'category',
        data: days.map((d) => d.date.slice(5)),
        axisLabel: { color: '#8b98a5' },
        axisLine: { lineStyle: { color: '#2a3542' } },
      },
      yAxis: {
        type: 'value',
        minInterval: 1,
        axisLabel: { color: '#8b98a5' },
        splitLine: { lineStyle: { color: '#2a3542' } },
      },
      series: SERIES.map((s) => ({
        name: s.name,
        type: 'bar',
        stack: 'events',
        barMaxWidth: 18,
        itemStyle: { color: s.color, borderColor: '#171e26', borderWidth: 1 },
        emphasis: { focus: 'series' },
        data: days.map((d) => d[s.key]),
      })),
    }),
    [days],
  );
  return (
    <section className="card">
      <h2>Events per day (30 days)</h2>
      <div className="ev-chart">
        <EChart option={option} />
      </div>
    </section>
  );
}

export default function EventsPage() {
  const active = useAsync(() => eventsApi.active(), [], 30_000);
  const summary = useAsync(() => eventsApi.summary(), [], 60_000);
  const daily = useAsync(() => eventsApi.daily(30), [], 300_000);
  const [err, setErr] = useState<string | undefined>();
  const { reload: reloadActive } = active;
  const { reload: reloadSummary } = summary;

  useEffect(() => {
    const h = () => {
      reloadActive();
      reloadSummary();
    };
    window.addEventListener(EVENTS_CHANGED, h);
    return () => window.removeEventListener(EVENTS_CHANGED, h);
  }, [reloadActive, reloadSummary]);

  const ack = async (id: number) => {
    setErr(undefined);
    try {
      await eventsApi.ack(id);
      notifyEventsChanged();
    } catch (e) {
      setErr(errMsg(e));
    }
  };
  const ackAll = async () => {
    setErr(undefined);
    try {
      await eventsApi.ackAll();
      notifyEventsChanged();
    } catch (e) {
      setErr(errMsg(e));
    }
  };

  const s = summary.data;
  return (
    <div className="page ev-page">
      <style>{CSS}</style>
      <h1 style={{ margin: 0 }}>Events</h1>
      {s && (
        <div className="ev-tiles">
          <div className="ev-tile">
            <div className="n">{s.active_count}</div>
            <div className="l">Active ({s.active_unacknowledged.total} unacknowledged)</div>
          </div>
          <div className="ev-tile">
            <div className="n" style={{ color: s.last_24h.fault ? 'var(--danger)' : undefined }}>
              {s.last_24h.fault}
            </div>
            <div className="l">Faults, 24 h ({s.last_7d.fault} in 7 d)</div>
          </div>
          <div className="ev-tile">
            <div className="n" style={{ color: s.last_24h.warning ? 'var(--warn)' : undefined }}>
              {s.last_24h.warning}
            </div>
            <div className="l">Warnings, 24 h ({s.last_7d.warning} in 7 d)</div>
          </div>
          <div className="ev-tile">
            <div className="n">{s.last_24h.info}</div>
            <div className="l">Info, 24 h ({s.last_7d.info} in 7 d)</div>
          </div>
        </div>
      )}
      {(active.error || err) && <p className="error">{active.error ?? err}</p>}
      <ActiveAlerts events={active.data ?? []} onAck={ack} onAckAll={ackAll} />
      {daily.data && <Timeline days={daily.data} />}
      <EventsHistory />
      <EventsRules />
    </div>
  );
}
