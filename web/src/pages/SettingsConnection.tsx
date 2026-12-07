import { type FormEvent, useEffect, useState } from 'react';
import { useAsync } from '../api/hooks';
import { errMsg, type ModbusSettings, settingsApi } from './SettingsApi';

const DEFAULTS: ModbusSettings = { host: '', port: 502, unit_id: 1, poll_interval_s: 5, simulator: true };

function ago(ts: string | null | undefined): string {
  if (!ts) return 'never';
  const s = Math.round((Date.now() - new Date(ts).getTime()) / 1000);
  if (s < 0) return 'just now';
  if (s < 60) return `${s}s ago`;
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  return new Date(ts).toLocaleString();
}

export function ConnectionForm() {
  const { data, error, loading } = useAsync(() => settingsApi.modbus(), []);
  const [form, setForm] = useState<ModbusSettings>(DEFAULTS);
  const [saving, setSaving] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | undefined>();

  useEffect(() => {
    if (data) setForm(data);
  }, [data]);

  const set = <K extends keyof ModbusSettings>(k: K, v: ModbusSettings[K]) => {
    setForm((f) => ({ ...f, [k]: v }));
    setMsg(undefined);
  };

  const save = async (e: FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      const saved = await settingsApi.saveModbus({ ...form, host: form.host.trim() });
      setForm(saved);
      setMsg({ ok: true, text: 'Saved. The collector picks up changes on its next poll.' });
    } catch (err) {
      setMsg({ ok: false, text: errMsg(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <form className="card settings-form" onSubmit={save}>
      <h2>Inverter connection</h2>
      {error && <p className="error">{error}</p>}
      <div className="settings-fields">
        <label>
          Host / IP
          <input
            value={form.host}
            placeholder="e.g. 192.168.1.50"
            onChange={(e) => set('host', e.target.value)}
            disabled={loading}
          />
        </label>
        <label>
          Port
          <input
            type="number"
            min={1}
            max={65535}
            value={form.port}
            onChange={(e) => set('port', Number(e.target.value))}
          />
        </label>
        <label>
          Unit ID
          <input
            type="number"
            min={1}
            max={247}
            value={form.unit_id}
            onChange={(e) => set('unit_id', Number(e.target.value))}
          />
        </label>
        <label>
          Poll interval (s)
          <input
            type="number"
            min={1}
            max={3600}
            step="any"
            value={form.poll_interval_s}
            onChange={(e) => set('poll_interval_s', Number(e.target.value))}
          />
        </label>
      </div>
      <label className="check">
        <input type="checkbox" checked={form.simulator} onChange={(e) => set('simulator', e.target.checked)} />
        Simulator mode (generate demo data instead of polling the inverter)
      </label>
      <div className="toolbar" style={{ marginBottom: 0 }}>
        <button className="primary" type="submit" disabled={saving || loading}>
          {saving ? 'Saving…' : 'Save'}
        </button>
        {msg && <span className={msg.ok ? 'muted' : 'error'}>{msg.text}</span>}
      </div>
    </form>
  );
}

export function CollectorStatusCard() {
  const { data, error } = useAsync(() => settingsApi.status(), [], 5000);
  const state = !data ? 'unknown' : data.simulator ? 'simulator' : data.connected ? 'connected' : 'disconnected';
  const color =
    state === 'connected' ? 'var(--battery)' : state === 'simulator' ? 'var(--grid)' : state === 'disconnected' ? 'var(--danger)' : 'var(--muted)';
  return (
    <div className="card">
      <h2>Collector status</h2>
      {error && <p className="error">{error}</p>}
      <div className="status-line">
        <span className="dot" style={{ background: color }} />
        <strong style={{ textTransform: 'capitalize' }}>{state}</strong>
      </div>
      {data ? (
        <table className="kv">
          <tbody>
            <tr>
              <th>Last poll</th>
              <td>{ago(data.last_poll)}</td>
            </tr>
            <tr>
              <th>Poll time</th>
              <td>{data.poll_ms} ms</td>
            </tr>
            {data.values !== undefined && (
              <tr>
                <th>Values</th>
                <td>{data.values}</td>
              </tr>
            )}
            <tr>
              <th>Last error</th>
              <td className={data.last_error ? 'error' : 'muted'}>{data.last_error ?? 'none'}</td>
            </tr>
          </tbody>
        </table>
      ) : (
        !error && <p className="muted">The collector has not reported yet.</p>
      )}
      <p className="muted small">Refreshes every 5 s.</p>
    </div>
  );
}
