// Unit 10: events, inverter faults & alerts. Active alerts, per-day timeline, history, rules.
import { useEffect, useMemo, useState } from 'react';
import EChart from '../components/EChart';
import { useAsync } from '../api/hooks';
import { cssVar } from '../widgets/lib/palette';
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
import './Events.css';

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
  { key: 'fault', name: 'Fault', color: '--danger' },
  { key: 'warning', name: 'Warning', color: '--warn' },
  { key: 'info', name: 'Info', color: '--grid' },
];

function Timeline({ days }: { days: DayCounts[] }) {
  const option = useMemo(() => {
    const muted = cssVar('--muted');
    const border = cssVar('--border');
    return {
      grid: { left: 36, right: 12, top: 32, bottom: 28 },
      legend: { top: 0, textStyle: { color: muted } },
      tooltip: { trigger: 'axis', axisPointer: { type: 'shadow' }, confine: true },
      xAxis: {
        type: 'category',
        data: days.map((d) => d.date.slice(5)),
        axisLabel: { color: muted },
        axisLine: { lineStyle: { color: border } },
      },
      yAxis: {
        type: 'value',
        minInterval: 1,
        axisLabel: { color: muted },
        splitLine: { lineStyle: { color: border } },
      },
      series: SERIES.map((s) => ({
        name: s.name,
        type: 'bar',
        stack: 'events',
        barMaxWidth: 18,
        itemStyle: { color: cssVar(s.color), borderColor: cssVar('--panel'), borderWidth: 1 },
        emphasis: { focus: 'series' },
        data: days.map((d) => d[s.key]),
      })),
    };
  }, [days]);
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
