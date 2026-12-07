// Small, consistent form controls for widget option editors. Each control edits one key of def.options.
import type { ReactNode } from 'react';
import type { WidgetDef } from '../../api/types';
import type { WidgetEditorProps } from '../registry';
import { optBool, optNum, optRecord, withOption } from './options';
import { seriesColors } from './palette';

interface Base extends WidgetEditorProps {
  k: string;
  label: string;
  wide?: boolean;
}

export function Editor({ children }: { children: ReactNode }) {
  return <div className="hs-editor">{children}</div>;
}

const raw = (def: WidgetDef, k: string) => def.options?.[k];

export function TextOpt({ def, onChange, k, label, wide, placeholder, multiline }: Base & { placeholder?: string; multiline?: boolean }) {
  const v = raw(def, k);
  const value = typeof v === 'string' ? v : '';
  return (
    <label className={wide || multiline ? 'wide' : undefined}>
      {label}
      {multiline ? (
        <textarea rows={6} value={value} placeholder={placeholder} onChange={(e) => onChange(withOption(def, k, e.target.value))} />
      ) : (
        <input value={value} placeholder={placeholder} onChange={(e) => onChange(withOption(def, k, e.target.value))} />
      )}
    </label>
  );
}

export function NumberOpt({ def, onChange, k, label, wide, placeholder, min, max, step }: Base & { placeholder?: string; min?: number; max?: number; step?: number }) {
  const n = optNum(def.options, k);
  return (
    <label className={wide ? 'wide' : undefined}>
      {label}
      <input
        type="number"
        value={n ?? ''}
        placeholder={placeholder ?? 'auto'}
        min={min}
        max={max}
        step={step ?? 'any'}
        onChange={(e) => {
          const s = e.target.value;
          const x = Number(s);
          onChange(withOption(def, k, s === '' || !Number.isFinite(x) ? undefined : x));
        }}
      />
    </label>
  );
}

export function SelectOpt({ def, onChange, k, label, wide, choices, dflt }: Base & { choices: [string, string][]; dflt: string }) {
  const v = raw(def, k);
  return (
    <label className={wide ? 'wide' : undefined}>
      {label}
      <select value={typeof v === 'string' ? v : dflt} onChange={(e) => onChange(withOption(def, k, e.target.value === dflt ? undefined : e.target.value))}>
        {choices.map(([value, text]) => (
          <option key={value} value={value}>
            {text}
          </option>
        ))}
      </select>
    </label>
  );
}

export function CheckOpt({ def, onChange, k, label, dflt = false }: Base & { dflt?: boolean }) {
  return (
    <label className="check">
      <input type="checkbox" checked={optBool(def.options, k, dflt)} onChange={(e) => onChange(withOption(def, k, e.target.checked))} />
      {label}
    </label>
  );
}

export const RANGE_CHOICES: [string, string][] = [
  ['', 'Dashboard range'],
  ['1h', 'Last hour'],
  ['6h', 'Last 6 hours'],
  ['24h', 'Last 24 hours'],
  ['2d', 'Last 2 days'],
  ['7d', 'Last 7 days'],
  ['30d', 'Last 30 days'],
  ['90d', 'Last 90 days'],
  ['1y', 'Last year'],
];

/** options.range override ('' = follow the dashboard range). */
export function RangeOpt(p: WidgetEditorProps) {
  return <SelectOpt {...p} k="range" label="Time range" choices={RANGE_CHOICES} dflt="" />;
}

/** options.thresholds as "value:color, value:color". */
export function ThresholdsOpt(p: WidgetEditorProps & { label?: string }) {
  return <TextOpt {...p} k="thresholds" label={p.label ?? 'Thresholds (value:color, …)'} placeholder="e.g. 3000:#d29922, 5000:#f85149" wide />;
}

/** Per-tag color pickers stored in options.colors {tagKey: '#rrggbb'}. */
export function ColorsOpt({ def, onChange }: WidgetEditorProps) {
  if (def.tags.length === 0) return null;
  const overrides = optRecord(def.options, 'colors');
  const colors = seriesColors(def.tags, overrides);
  return (
    <>
      {def.tags.map((t) => (
        <label key={t}>
          {t}
          <input
            type="color"
            value={/^#[0-9a-f]{6}$/i.test(colors[t]) ? colors[t] : '#888888'}
            onChange={(e) => onChange(withOption(def, 'colors', { ...overrides, [t]: e.target.value }))}
          />
        </label>
      ))}
    </>
  );
}
