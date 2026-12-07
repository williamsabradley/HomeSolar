// Unit 6: dashboard time-range picker (presets or custom absolute) and auto-refresh selector.
import { useState } from 'react';
import type { TimeRange } from '../api/types';
import { rangeToMs } from '../widgets/lib/range';
import { fromLocalInput, presetOf, RANGE_PRESETS, rangeLabel, REFRESH_CHOICES, toLocalInput } from './DashboardUtil';

const CUSTOM = 'custom';
const OTHER = 'other';

export function RangePicker({ range, onChange }: { range: TimeRange; onChange: (r: TimeRange) => void }) {
  const preset = presetOf(range);
  const [custom, setCustom] = useState<{ from: string; to: string } | null>(null);
  const openCustom = () => {
    const { from, to } = rangeToMs(range);
    setCustom({ from: toLocalInput(from), to: toLocalInput(to) });
  };
  const cf = custom ? fromLocalInput(custom.from) : undefined;
  const ct = custom ? fromLocalInput(custom.to) : undefined;
  const customOk = cf !== undefined && ct !== undefined && cf < ct;

  return (
    <span className="hs-range">
      <select
        aria-label="Time range"
        value={custom ? CUSTOM : (preset ?? OTHER)}
        onChange={(e) => {
          const v = e.target.value;
          if (v === CUSTOM) openCustom();
          else if (v !== OTHER) {
            setCustom(null);
            onChange({ from: `now-${v}`, to: 'now' });
          }
        }}
      >
        {RANGE_PRESETS.map(([k, label]) => (
          <option key={k} value={k}>
            {label}
          </option>
        ))}
        {!preset && !custom && <option value={OTHER}>{rangeLabel(range)}</option>}
        <option value={CUSTOM}>Custom…</option>
      </select>
      {custom && (
        <span className="hs-range-custom">
          <input type="datetime-local" aria-label="From" value={custom.from} onChange={(e) => setCustom({ ...custom, from: e.target.value })} />
          <span className="muted">→</span>
          <input type="datetime-local" aria-label="To" value={custom.to} onChange={(e) => setCustom({ ...custom, to: e.target.value })} />
          <button
            className="primary"
            disabled={!customOk}
            onClick={() => {
              if (cf === undefined || ct === undefined) return;
              setCustom(null);
              onChange({ from: cf, to: ct });
            }}
          >
            Apply
          </button>
          <button onClick={() => setCustom(null)}>Cancel</button>
        </span>
      )}
    </span>
  );
}

export function RefreshPicker({ value, onChange }: { value: number; onChange: (s: number) => void }) {
  const known = REFRESH_CHOICES.some(([s]) => s === value);
  return (
    <label className="hs-inline" title="Auto-refresh interval">
      ⟳
      <select aria-label="Auto-refresh" value={value} onChange={(e) => onChange(Number(e.target.value))}>
        {REFRESH_CHOICES.map(([s, label]) => (
          <option key={s} value={s}>
            {label}
          </option>
        ))}
        {!known && <option value={value}>{value}s</option>}
      </select>
    </label>
  );
}
