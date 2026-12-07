// Dev-only gallery: one of each widget with sample tags. Not routed; the dashboard unit may link it.
import { useState } from 'react';
import type { TimeRange, WidgetDef } from '../api/types';
import './index';
import { getWidget } from './registry';
import WidgetFrame from './WidgetFrame';

const sample = (id: string, type: string, title: string, tags: string[], options: Record<string, unknown> = {}): WidgetDef => ({
  id,
  type,
  title,
  tags,
  x: 0,
  y: 0,
  w: 6,
  h: 4,
  options,
});

export const GALLERY_SAMPLES: WidgetDef[] = [
  sample('g-line', 'line', 'Power (line, band, thresholds)', ['pv_power', 'load_power', 'battery_soc'], { band: true, thresholds: '5000:#f85149' }),
  sample('g-area', 'line', 'Power (stacked area)', ['pv1_power', 'pv2_power'], { style: 'area', stacked: true }),
  sample('g-bar', 'bar', 'Daily generation (bar)', ['gen_today', 'load_today'], { bucket: 'day', range: '7d' }),
  sample('g-bar2', 'bar', 'Hourly energy (counter delta)', ['gen_total', 'import_total'], { bucket: 'hour', stacked: true, range: '24h' }),
  sample('g-gauge', 'gauge', 'Battery SOC', ['battery_soc'], { min: 0, max: 100, thresholds: '0:#f85149, 20:#d29922, 50:#3fb950' }),
  sample('g-stat', 'stat', 'Solar power', ['pv_power'], { compare: true, hours: 6 }),
  sample('g-stat2', 'stat', 'Generated (24h)', ['pv_power'], { value: 'energy', hours: 24 }),
  sample('g-pie', 'pie', 'Load share', ['grid_import_power', 'battery_discharge_power', 'pv_power']),
  sample('g-pie2', 'pie', 'Energy mix (24h)', ['pv_power', 'grid_import_power', 'battery_discharge_power'], { mode: 'energy', range: '24h' }),
  sample('g-heat', 'heatmap', 'PV power by hour', ['pv_power'], { range: '7d' }),
  sample('g-scatter', 'scatter', 'PV power vs inverter temp', ['pv_power', 'inverter_temp']),
  sample('g-table', 'table', 'Latest values', ['pv_power', 'load_power', 'battery_soc', 'grid_frequency', 'inverter_temp']),
  sample('g-table2', 'table', 'Stats (24h)', ['pv_power', 'load_power', 'battery_soc'], { mode: 'stats' }),
  sample('g-sankey', 'sankey', 'Energy flow', []),
  sample('g-text', 'text', 'Note', [], { text: '# HomeSolar\nWidget **gallery** with *sample* tags.\n- zoom the line chart to sharpen it\n- `bar` shows energy per period' }),
];

export default function Gallery() {
  const [range, setRange] = useState<TimeRange>({ from: 'now-24h', to: 'now' });
  const [editing, setEditing] = useState<string | null>(null);
  const [defs, setDefs] = useState<WidgetDef[]>(GALLERY_SAMPLES);
  return (
    <div className="page">
      <h1>Widget gallery</h1>
      <div className="toolbar">
        <label>
          Range
          <select value={String(range.from)} onChange={(e) => setRange({ from: e.target.value, to: 'now' })}>
            {['now-1h', 'now-6h', 'now-24h', 'now-7d', 'now-30d', 'now-1y'].map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </select>
        </label>
      </div>
      <div className="hs-gallery">
        {defs.map((def) => {
          const w = getWidget(def.type);
          if (!w) return null;
          const C = w.component;
          const E = w.optionsEditor;
          return (
            <div key={def.id}>
              <WidgetFrame
                title={`${def.title} · ${w.label}`}
                actions={E && <button onClick={() => setEditing(editing === def.id ? null : def.id)}>{editing === def.id ? 'Done' : 'Options'}</button>}
              >
                {editing === def.id && E ? (
                  <div style={{ overflow: 'auto', height: '100%', padding: '0.5rem' }}>
                    <E def={def} onChange={(d) => setDefs((all) => all.map((x) => (x.id === d.id ? d : x)))} />
                  </div>
                ) : (
                  <C def={def} range={range} />
                )}
              </WidgetFrame>
            </div>
          );
        })}
      </div>
    </div>
  );
}
