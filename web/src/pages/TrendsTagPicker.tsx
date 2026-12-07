// Trend explorer (unit 9): tag picker (search, group filter, virtual tags) and per-series settings.
import { useMemo, useState } from 'react';
import type { Tag } from '../api/types';
import { MAX_TAGS, newTrendTag, STYLES, type AxisSide, type SeriesStyle, type TrendTag } from './TrendsApi';

const ALL = '';
const VIRTUAL = '\u0000virtual';

export function TrendsTagPicker({ tags, error, selected, colors, onChange }: { tags: Tag[] | undefined; error?: string; selected: TrendTag[]; colors: Record<string, string>; onChange: (t: TrendTag[]) => void }) {
  const [search, setSearch] = useState('');
  const [group, setGroup] = useState(ALL);
  const groups = useMemo(() => [...new Set((tags ?? []).map((t) => t.grp))].sort(), [tags]);
  const hasVirtual = (tags ?? []).some((t) => t.source === 'virtual');
  const q = search.trim().toLowerCase();
  const shown = useMemo(
    () =>
      (tags ?? []).filter((t) => {
        if (group === VIRTUAL ? t.source !== 'virtual' : group !== ALL && t.grp !== group) return false;
        if (!q) return true;
        return t.key.toLowerCase().includes(q) || t.name.toLowerCase().includes(q) || t.unit.toLowerCase().includes(q) || t.grp.toLowerCase().includes(q);
      }),
    [tags, group, q],
  );
  const sel = new Set(selected.map((t) => t.key));
  const full = selected.length >= MAX_TAGS;
  const toggle = (key: string) => {
    if (sel.has(key)) onChange(selected.filter((t) => t.key !== key));
    else if (!full) onChange([...selected, newTrendTag(key)]);
  };

  return (
    <div className="tr-picker">
      <input type="search" placeholder="Search tags…" value={search} onChange={(e) => setSearch(e.target.value)} aria-label="Search tags" />
      <select value={group} onChange={(e) => setGroup(e.target.value)} aria-label="Group filter">
        <option value={ALL}>All groups</option>
        {hasVirtual && <option value={VIRTUAL}>Virtual tags</option>}
        {groups.map((g) => (
          <option key={g} value={g}>
            {g}
          </option>
        ))}
      </select>
      <div className="muted tr-small">
        {selected.length}/{MAX_TAGS} selected
        {selected.length > 0 && (
          <button className="link" style={{ marginLeft: '0.5rem' }} onClick={() => onChange([])}>
            clear
          </button>
        )}
      </div>
      <div className="tr-taglist">
        {error && <div className="error">{error}</div>}
        {!tags && !error && <div className="muted">Loading…</div>}
        {shown.map((t) => {
          const on = sel.has(t.key);
          return (
            <label key={t.key} className={`tr-tag${on ? ' on' : ''}`} title={`${t.key}${t.description ? ` — ${t.description}` : ''}`}>
              <input type="checkbox" checked={on} disabled={!on && full} onChange={() => toggle(t.key)} />
              <span className="tr-dot" style={{ background: on ? colors[t.key] : 'transparent' }} />
              <span className="tr-tag-name">
                {t.name}
                {t.source === 'virtual' && <span className="tr-virtual">ƒ</span>}
              </span>
              <span className="muted tr-small">{t.unit}</span>
            </label>
          );
        })}
        {tags && shown.length === 0 && <div className="muted">No matching tags.</div>}
      </div>
    </div>
  );
}

/** Per-series settings: color, style, axis, min/max band, order, remove. */
export function TrendsSeriesList({ selected, meta, colors, onChange }: { selected: TrendTag[]; meta: Map<string, Tag> | undefined; colors: Record<string, string>; onChange: (t: TrendTag[]) => void }) {
  if (selected.length === 0) return null;
  const set = (i: number, patch: Partial<TrendTag>) => onChange(selected.map((t, j) => (j === i ? { ...t, ...patch } : t)));
  const move = (i: number, d: number) => {
    const j = i + d;
    if (j < 0 || j >= selected.length) return;
    const next = [...selected];
    [next[i], next[j]] = [next[j], next[i]];
    onChange(next);
  };
  return (
    <div className="tr-series">
      {selected.map((t, i) => {
        const m = meta?.get(t.key);
        return (
          <div key={t.key} className="tr-series-row">
            <input type="color" value={colors[t.key] ?? '#888888'} onChange={(e) => set(i, { color: e.target.value })} title="Color" aria-label={`Color of ${t.key}`} />
            <span className={m ? 'tr-series-name' : 'tr-series-name error'} title={t.key}>
              {m?.name ?? `${t.key} (unknown)`} <span className="muted tr-small">{m?.unit}</span>
            </span>
            <select value={t.style} onChange={(e) => set(i, { style: e.target.value as SeriesStyle })} aria-label={`Style of ${t.key}`}>
              {STYLES.map((s) => (
                <option key={s} value={s}>
                  {s}
                </option>
              ))}
            </select>
            <select value={t.axis} onChange={(e) => set(i, { axis: e.target.value as AxisSide })} aria-label={`Axis of ${t.key}`}>
              <option value="auto">axis: auto</option>
              <option value="left">axis: left</option>
              <option value="right">axis: right</option>
            </select>
            <label className="tr-check" title="Shade the min/max of each bucket when the data is aggregated">
              <input type="checkbox" checked={t.show_minmax} onChange={(e) => set(i, { show_minmax: e.target.checked })} />
              min/max
            </label>
            <span className="tr-series-btns">
              {t.color && (
                <button className="link" onClick={() => set(i, { color: undefined })} title="Default color">
                  ↺
                </button>
              )}
              <button className="link" disabled={i === 0} onClick={() => move(i, -1)} aria-label={`Move ${t.key} up`}>
                ↑
              </button>
              <button className="link" disabled={i === selected.length - 1} onClick={() => move(i, 1)} aria-label={`Move ${t.key} down`}>
                ↓
              </button>
              <button className="link" onClick={() => onChange(selected.filter((_, j) => j !== i))} aria-label={`Remove ${t.key}`}>
                ✕
              </button>
            </span>
          </div>
        );
      })}
    </div>
  );
}
