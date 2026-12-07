import { type FormEvent, useEffect, useState } from 'react';
import { useAsync } from '../api/hooks';
import {
  coverageDays,
  fmtBytes,
  fmtDate,
  GB,
  type RolloverSummary,
  type StorageInfo,
  storageApi,
} from './StorageApi';

const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e));

const TIER_LABEL: Record<string, string> = {
  raw: 'Raw (every poll)',
  '1m': '1-minute aggregate',
  '15m': '15-minute aggregate',
  '1h': 'Hourly aggregate',
  '1d': 'Daily aggregate',
};

function UsageBar({ info }: { info: StorageInfo }) {
  const cap = info.max_db_gb * GB;
  const frac = cap > 0 ? info.total_bytes / cap : 0;
  const color = frac >= 0.95 ? 'var(--danger)' : frac >= 0.8 ? 'var(--warn)' : 'var(--battery)';
  return (
    <div>
      <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: '0.4rem' }}>
        <strong>
          {fmtBytes(info.total_bytes)} of {info.max_db_gb} GB
        </strong>
        <span style={{ color }}>{(frac * 100).toFixed(1)}%</span>
      </div>
      <div
        role="progressbar"
        aria-valuenow={Math.round(frac * 100)}
        aria-valuemin={0}
        aria-valuemax={100}
        style={{
          position: 'relative',
          height: 14,
          background: 'var(--panel-2)',
          border: '1px solid var(--border)',
          borderRadius: 7,
          overflow: 'hidden',
        }}
      >
        <div style={{ width: `${Math.min(100, frac * 100)}%`, height: '100%', background: color }} />
        <div
          title={`Rollover target (${Math.round(info.target_fraction * 100)}%)`}
          style={{
            position: 'absolute',
            top: 0,
            bottom: 0,
            left: `${info.target_fraction * 100}%`,
            borderLeft: '2px dashed var(--muted)',
          }}
        />
      </div>
    </div>
  );
}

function CapForm({ info, onSaved }: { info: StorageInfo; onSaved: () => void }) {
  const [cap, setCap] = useState(String(info.max_db_gb));
  const [saving, setSaving] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | undefined>();
  useEffect(() => setCap(String(info.max_db_gb)), [info.max_db_gb]);

  const save = async (e: FormEvent) => {
    e.preventDefault();
    const v = Number(cap);
    if (!Number.isFinite(v) || v < 0.05 || v > 10000) {
      setMsg({ ok: false, text: 'Enter a size between 0.05 and 10000 GB.' });
      return;
    }
    setSaving(true);
    try {
      await storageApi.setCap(v);
      setMsg({ ok: true, text: 'Saved. The rollover job checks the size every 10 minutes.' });
      onSaved();
    } catch (err) {
      setMsg({ ok: false, text: errMsg(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <form onSubmit={save} className="toolbar" style={{ marginTop: '1rem', marginBottom: 0, alignItems: 'flex-end' }}>
      <label>
        Size cap (GB)
        <input
          type="number"
          step="any"
          min={0.05}
          max={10000}
          value={cap}
          onChange={(e) => {
            setCap(e.target.value);
            setMsg(undefined);
          }}
          style={{ width: '9rem' }}
        />
      </label>
      <button className="primary" type="submit" disabled={saving || Number(cap) === info.max_db_gb}>
        {saving ? 'Saving…' : 'Save'}
      </button>
      {msg && <span className={msg.ok ? 'muted' : 'error'}>{msg.text}</span>}
    </form>
  );
}

function TierTable({ info }: { info: StorageInfo }) {
  return (
    <div className="table-scroll">
      <table className="sticky-first">
        <thead>
          <tr>
            <th>Tier</th>
            <th>Table</th>
            <th>Size</th>
            <th>Chunks</th>
            <th>Oldest → newest</th>
            <th>Coverage</th>
            <th>Always kept</th>
          </tr>
        </thead>
        <tbody>
          {info.tables.map((t) => {
            const days = coverageDays(t);
            return (
              <tr key={t.name}>
                <td>{TIER_LABEL[t.tier] ?? t.tier}</td>
                <td>
                  <code>{t.name}</code>
                </td>
                <td>
                  {fmtBytes(t.bytes)}
                  {t.compressed_chunks > 0 && t.uncompressed_bytes ? (
                    <div className="muted" style={{ fontSize: '0.85em' }}>
                      compressed {fmtBytes(t.uncompressed_bytes)} → {fmtBytes(t.compressed_bytes)}
                    </div>
                  ) : null}
                </td>
                <td>
                  {t.chunks}
                  {t.compressed_chunks > 0 && <span className="muted"> ({t.compressed_chunks} compressed)</span>}
                </td>
                <td>
                  {t.oldest ? (
                    <>
                      {fmtDate(t.oldest)} → {fmtDate(t.newest)}
                    </>
                  ) : (
                    <span className="muted">no data</span>
                  )}
                </td>
                <td>{days === null ? '–' : `${days.toFixed(1)} days`}</td>
                <td>{t.keep_days === null ? 'forever' : `${t.keep_days} days`}</td>
              </tr>
            );
          })}
          {info.tables.length === 0 && (
            <tr>
              <td colSpan={7} className="muted">
                No time-series tables found.
              </td>
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

function RolloverInfo({ r }: { r: RolloverSummary | null }) {
  if (!r) return <p className="muted">No data has been rolled over yet.</p>;
  const byTable = new Map<string, { n: number; end: number }>();
  for (const d of r.dropped_chunks) {
    const cur = byTable.get(d.table);
    const end = new Date(d.range_end).getTime();
    byTable.set(d.table, { n: (cur?.n ?? 0) + 1, end: cur ? Math.max(cur.end, end) : end });
  }
  return (
    <div>
      <p style={{ margin: '0 0 0.5rem' }}>
        <strong>{fmtDate(r.ts)}</strong> <span className="muted">(cap {r.max_db_gb} GB)</span>
      </p>
      <p style={{ margin: '0 0 0.5rem' }}>{r.message}</p>
      {byTable.size > 0 && (
        <ul style={{ margin: 0 }}>
          {[...byTable].map(([table, v]) => (
            <li key={table}>
              <code>{table}</code>: {v.n} chunk{v.n === 1 ? '' : 's'} before {new Date(v.end).toLocaleString()}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export default function StoragePage() {
  const { data, error, loading, reload } = useAsync(() => storageApi.info(), [], 60_000);
  const [running, setRunning] = useState(false);
  const [runMsg, setRunMsg] = useState<{ ok: boolean; text: string } | undefined>();

  const runNow = async () => {
    if (
      !window.confirm(
        'Run the rollover now? If the database is over the cap, the oldest data is permanently deleted.',
      )
    )
      return;
    setRunning(true);
    setRunMsg(undefined);
    try {
      const r = await storageApi.rollover();
      setRunMsg({ ok: !r.still_over_cap, text: r.message });
      await reload();
    } catch (err) {
      setRunMsg({ ok: false, text: errMsg(err) });
    } finally {
      setRunning(false);
    }
  };

  return (
    <div className="page">
      <h1>Storage</h1>
      {error && <p className="error">{error}</p>}
      {!data && loading && <p className="muted">Loading…</p>}
      {data && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: '1rem' }}>
          <div className="card">
            <h2>Database size</h2>
            <UsageBar info={data} />
            <CapForm info={data} onSaved={reload} />
          </div>

          <div className="card">
            <h2>Resolution tiers</h2>
            <TierTable info={data} />
          </div>

          <div className="card">
            <h2>Last rollover</h2>
            <RolloverInfo r={data.last_rollover} />
            {data.last_check && (
              <p className={data.over_cap ? 'error' : 'muted'}>
                Last size check {fmtDate(data.last_check)}
                {data.last_message ? `: ${data.last_message}` : ''}
              </p>
            )}
            <div className="toolbar" style={{ marginTop: '0.75rem', marginBottom: 0 }}>
              <button className="danger" onClick={runNow} disabled={running}>
                {running ? 'Running…' : 'Run rollover now'}
              </button>
              {runMsg && <span className={runMsg.ok ? 'muted' : 'error'}>{runMsg.text}</span>}
            </div>
          </div>

          <div className="card">
            <h2>How rollover works</h2>
            <p>
              Every poll is stored in the raw table. TimescaleDB rolls it up into 1-minute, 15-minute, hourly and
              daily aggregates; charts pick the coarsest tier that still gives enough points, so zooming out reads
              the small aggregates and zooming in reads raw data. Raw chunks older than 7 days are compressed
              (typically 10–20× smaller).
            </p>
            <p>
              Every 10 minutes (and a minute after start-up) the database size is compared to the cap. When it is
              over, the aggregates are brought up to date and then whole chunks are dropped, oldest first and never
              before they have been rolled up into the coarser tiers, until the size is below{' '}
              {Math.round(data.target_fraction * 100)}% of the cap, in this order:
            </p>
            <ol>
              <li>raw samples, always keeping the most recent 4 days;</li>
              <li>1-minute aggregate, keeping at least 14 days;</li>
              <li>15-minute aggregate, keeping at least 90 days;</li>
              <li>only if still above the target after that: hourly aggregate, keeping at least 90 days.</li>
            </ol>
            <p className="muted" style={{ marginBottom: 0 }}>
              The daily aggregate is kept forever. If the cap still cannot be met, a warning is logged on the
              Events page; raise the cap. Each rollover is recorded there as a system event.
            </p>
          </div>
        </div>
      )}
    </div>
  );
}
