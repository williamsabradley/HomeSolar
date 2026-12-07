// Tariff settings card for /costs (unit 15).
import { useEffect, useState } from 'react';
import { useAsync } from '../api/hooks';
import { applyPreset, costsApi, DAY_NAMES, type ExportPeriod, type ImportPeriod, importGaps, type Tariff } from './CostsApi';

const errMsg = (e: unknown) => (e instanceof Error ? e.message : String(e));

function NumIn({ value, onChange, step = 0.01, width = 90 }: { value: number; onChange: (v: number) => void; step?: number; width?: number }) {
  const [s, setS] = useState(String(value));
  useEffect(() => setS(String(value)), [value]);
  return (
    <input
      type="number"
      step={step}
      value={s}
      style={{ width }}
      onChange={(e) => {
        setS(e.target.value);
        const v = Number(e.target.value);
        if (e.target.value !== '' && Number.isFinite(v)) onChange(v);
      }}
    />
  );
}

export default function TariffCard({ onSaved }: { onSaved?: () => void }) {
  const saved = useAsync(() => costsApi.tariff(), []);
  const presets = useAsync(() => costsApi.presets(), []);
  const [t, setT] = useState<Tariff | undefined>();
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | undefined>();
  const [saving, setSaving] = useState(false);
  const [presetId, setPresetId] = useState('');
  useEffect(() => {
    if (saved.data) setT(structuredClone(saved.data));
  }, [saved.data]);

  if (saved.error) return <p className="error">{saved.error}</p>;
  if (!t) return <p className="muted">Loading tariff…</p>;

  const dirty = JSON.stringify(t) !== JSON.stringify(saved.data);
  const gaps = importGaps(t.import_periods);
  const setImp = (i: number, p: Partial<ImportPeriod>) =>
    setT({ ...t, import_periods: t.import_periods.map((x, j) => (j === i ? { ...x, ...p } : x)) });
  const setExp = (i: number, p: Partial<ExportPeriod>) =>
    setT({ ...t, export_periods: t.export_periods.map((x, j) => (j === i ? { ...x, ...p } : x)) });
  const move = <X,>(list: X[], i: number, d: number): X[] => {
    const j = i + d;
    if (j < 0 || j >= list.length) return list;
    const c = [...list];
    [c[i], c[j]] = [c[j], c[i]];
    return c;
  };
  const preset = presets.data?.find((p) => p.id === presetId);

  const save = async () => {
    setSaving(true);
    setMsg(undefined);
    try {
      const r = await costsApi.saveTariff(t);
      saved.setData(r);
      setMsg({ ok: true, text: 'Tariff saved.' });
      onSaved?.();
    } catch (e) {
      setMsg({ ok: false, text: errMsg(e) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="card">
      <h2>Tariff</h2>
      <div className="toolbar">
        <select value={presetId} onChange={(e) => setPresetId(e.target.value)}>
          <option value="">Choose a preset…</option>
          {presets.data?.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
              {p.placeholder ? ' (placeholder rates)' : ''}
            </option>
          ))}
        </select>
        <button disabled={!preset} onClick={() => preset && setT(applyPreset(t, preset))}>
          Apply {preset ? (preset.applies === 'all' ? 'whole plan' : preset.applies === 'import' ? 'import side' : 'export side') : ''}
        </button>
      </div>
      {preset && (
        <p className={preset.placeholder ? 'error' : 'muted'} style={{ fontSize: '0.85rem', marginTop: 0 }}>
          {preset.description}
        </p>
      )}
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: '0.75rem', marginBottom: '1rem' }}>
        <label style={{ flex: '1 1 260px' }}>
          Plan name
          <input value={t.plan_name} onChange={(e) => setT({ ...t, plan_name: e.target.value })} />
        </label>
        <label>
          Supply (c/day)
          <NumIn value={t.supply_c_per_day} onChange={(v) => setT({ ...t, supply_c_per_day: v })} />
        </label>
        <label>
          Export cap (kWh/day)
          <input
            type="number"
            style={{ width: '8rem' }}
            placeholder="no cap"
            value={t.export_daily_cap_kwh ?? ''}
            onChange={(e) => setT({ ...t, export_daily_cap_kwh: e.target.value === '' ? null : Number(e.target.value) })}
          />
        </label>
        <label>
          Effective from
          <input type="date" value={t.effective_from} onChange={(e) => setT({ ...t, effective_from: e.target.value })} />
        </label>
        <label style={{ flexDirection: 'row', alignItems: 'center', alignSelf: 'flex-end' }}>
          <input type="checkbox" checked={t.gst_included} onChange={(e) => setT({ ...t, gst_included: e.target.checked })} />
          Rates include GST
        </label>
      </div>

      <h3 style={{ fontSize: '1rem', margin: '0 0 0.4rem' }}>Import periods (first match wins)</h3>
      <div className="table-scroll">
        <table className="stack-table tariff-table">
          <thead>
            <tr>
              <th>Name</th>
              <th>c/kWh</th>
              <th>Start</th>
              <th>End</th>
              <th>Days</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {t.import_periods.map((p, i) => (
              <tr key={i}>
                <td data-label="Name">
                  <input value={p.name} aria-label="Period name" onChange={(e) => setImp(i, { name: e.target.value })} />
                </td>
                <td data-label="c/kWh">
                  <NumIn value={p.c_per_kwh} onChange={(v) => setImp(i, { c_per_kwh: v })} />
                </td>
                <td data-label="Start">
                  <input value={p.start} className="tariff-time" aria-label="Start time" onChange={(e) => setImp(i, { start: e.target.value })} />
                </td>
                <td data-label="End">
                  <input value={p.end} className="tariff-time" aria-label="End time" onChange={(e) => setImp(i, { end: e.target.value })} />
                </td>
                <td data-label="Days" style={{ whiteSpace: 'nowrap' }}>
                  <span className="tariff-days">
                  {DAY_NAMES.map((d, di) => (
                    <label key={d} style={{ display: 'inline-flex', flexDirection: 'row', alignItems: 'center', gap: 2, marginRight: 6 }}>
                      <input
                        type="checkbox"
                        checked={p.days.includes(di)}
                        onChange={(e) =>
                          setImp(i, { days: e.target.checked ? [...p.days, di].sort((a, b) => a - b) : p.days.filter((x) => x !== di) })
                        }
                      />
                      {d}
                    </label>
                  ))}
                  </span>
                </td>
                <td className="tariff-actions" style={{ whiteSpace: 'nowrap' }}>
                  <button title="Move up" onClick={() => setT({ ...t, import_periods: move(t.import_periods, i, -1) })}>
                    ↑
                  </button>{' '}
                  <button className="danger" onClick={() => setT({ ...t, import_periods: t.import_periods.filter((_, j) => j !== i) })}>
                    Remove
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <button
        style={{ margin: '0.5rem 0' }}
        onClick={() =>
          setT({ ...t, import_periods: [...t.import_periods, { name: 'New period', c_per_kwh: 0, days: [0, 1, 2, 3, 4, 5, 6], start: '00:00', end: '00:00' }] })
        }
      >
        Add import period
      </button>
      {gaps.length > 0 && (
        <p className="error" style={{ fontSize: '0.85rem' }}>
          Not covered: {gaps.slice(0, 6).join(', ')}
          {gaps.length > 6 ? ` and ${gaps.length - 6} more` : ''}. Every minute of every day needs an import rate.
        </p>
      )}

      <h3 style={{ fontSize: '1rem', margin: '1rem 0 0.4rem' }}>Export (buyback) periods, every day</h3>
      <div className="table-scroll">
      <table className="stack-table tariff-table">
        <thead>
          <tr>
            <th>Name</th>
            <th>c/kWh</th>
            <th>Start</th>
            <th>End</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {t.export_periods.map((p, i) => (
            <tr key={i}>
              <td data-label="Name">
                <input value={p.name} aria-label="Period name" onChange={(e) => setExp(i, { name: e.target.value })} />
              </td>
              <td data-label="c/kWh">
                <NumIn value={p.c_per_kwh} onChange={(v) => setExp(i, { c_per_kwh: v })} />
              </td>
              <td data-label="Start">
                <input value={p.start} className="tariff-time" aria-label="Start time" onChange={(e) => setExp(i, { start: e.target.value })} />
              </td>
              <td data-label="End">
                <input value={p.end} className="tariff-time" aria-label="End time" onChange={(e) => setExp(i, { end: e.target.value })} />
              </td>
              <td className="tariff-actions">
                <button className="danger" onClick={() => setT({ ...t, export_periods: t.export_periods.filter((_, j) => j !== i) })}>
                  Remove
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      </div>
      <button
        style={{ margin: '0.5rem 0' }}
        onClick={() => setT({ ...t, export_periods: [...t.export_periods, { name: 'New period', c_per_kwh: 0, start: '00:00', end: '00:00' }] })}
      >
        Add export period
      </button>
      <p className="muted" style={{ fontSize: '0.8rem' }}>
        Times are local HH:MM; an end at or before the start wraps past midnight, and equal start and end means all day. Exports outside every
        period earn nothing.
      </p>

      <div className="toolbar" style={{ marginTop: '0.75rem', marginBottom: 0 }}>
        <button className="primary" disabled={saving || !dirty} onClick={save}>
          {saving ? 'Saving…' : 'Save tariff'}
        </button>
        <button disabled={!dirty} onClick={() => saved.data && setT(structuredClone(saved.data))}>
          Revert
        </button>
        {msg && <span className={msg.ok ? 'muted' : 'error'}>{msg.text}</span>}
      </div>
      {t.note && (
        <p className="muted" style={{ fontSize: '0.8rem' }}>
          Note: {t.note}
        </p>
      )}
    </div>
  );
}
