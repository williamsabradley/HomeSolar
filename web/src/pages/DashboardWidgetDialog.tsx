// Unit 6: "Add widget" / "Edit widget" dialog: type picker, title, tag multi-select (search + group
// filter, respecting the type's maxTags), the widget's own options editor and a live preview.
import { useEffect, useMemo, useState } from 'react';
import type { Tag, TimeRange, WidgetDef } from '../api/types';
import { getWidget, listWidgets, WidgetFrame, type WidgetType } from '../widgets';
import { bottomY, newWidgetId } from './DashboardUtil';
import { DashboardModal } from './DashboardModal';
import WidgetBoundary from './DashboardWidgetBoundary';

interface Props {
  /** Widget being edited; undefined to add a new one. */
  initial?: WidgetDef;
  widgets: WidgetDef[];
  tags: Tag[] | undefined;
  tagsError?: string;
  range: TimeRange;
  onSave: (def: WidgetDef) => void;
  onClose: () => void;
}

/** Trim the tag list to what a widget type accepts. */
function fitTags(tags: string[], wt: WidgetType | undefined): string[] {
  if (wt?.maxTags === undefined) return tags;
  return tags.slice(0, wt.maxTags);
}

export default function DashboardWidgetDialog({ initial, widgets, tags, tagsError, range, onSave, onClose }: Props) {
  const [def, setDef] = useState<WidgetDef | undefined>(initial);
  const wt = def ? getWidget(def.type) : undefined;

  const pickType = (t: WidgetType) => {
    if (def) {
      if (t.type === def.type) return;
      // Options are type-specific: keep only the generic ones. A new widget also takes the new default size.
      const keep: Record<string, unknown> = {};
      for (const k of ['range', 'colors']) if (def.options[k] !== undefined) keep[k] = def.options[k];
      const size = initial ? {} : t.defaultSize;
      setDef({ ...def, ...size, type: t.type, tags: fitTags(def.tags, t), options: keep });
      return;
    }
    setDef({
      id: newWidgetId(widgets),
      type: t.type,
      title: '',
      tags: [],
      x: 0,
      y: bottomY(widgets),
      w: t.defaultSize.w,
      h: t.defaultSize.h,
      options: {},
    });
  };

  const canSave = def !== undefined && wt !== undefined;
  return (
    <DashboardModal
      title={initial ? 'Edit widget' : def ? `Add widget: ${wt?.label ?? def.type}` : 'Add widget'}
      onClose={onClose}
      wide
      footer={
        <>
          {!initial && def && (
            <button onClick={() => setDef(undefined)} style={{ marginRight: 'auto' }}>
              ← Change type
            </button>
          )}
          <button onClick={onClose}>Cancel</button>
          <button className="primary" disabled={!canSave} onClick={() => def && onSave({ ...def, title: def.title.trim() })}>
            {initial ? 'Apply' : 'Add'}
          </button>
        </>
      }
    >
      {!def ? (
        <TypePicker onPick={pickType} />
      ) : (
        <div className="hs-dlg-cols">
          <div className="hs-dlg-form">
            <div className="hs-dlg-row">
              <label style={{ flex: 2 }}>
                Title
                <input autoFocus value={def.title} placeholder={wt?.label ?? 'Widget title'} onChange={(e) => setDef({ ...def, title: e.target.value })} />
              </label>
              <label style={{ flex: 1 }}>
                Type
                <select
                  value={def.type}
                  onChange={(e) => {
                    const t = getWidget(e.target.value);
                    if (t) pickType(t);
                  }}
                >
                  {!wt && <option value={def.type}>{def.type} (unknown)</option>}
                  {listWidgets().map((t) => (
                    <option key={t.type} value={t.type}>
                      {t.label}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            {wt?.maxTags !== 0 && (
              <TagPicker tags={tags} error={tagsError} selected={def.tags} max={wt?.maxTags} onChange={(sel) => setDef({ ...def, tags: sel })} />
            )}
            {wt?.optionsEditor && (
              <fieldset className="hs-dlg-options">
                <legend>Options</legend>
                <wt.optionsEditor def={def} onChange={(d) => setDef({ ...d, id: def.id, type: def.type })} />
              </fieldset>
            )}
          </div>
          <div className="hs-dlg-preview">
            <div className="muted small">Preview</div>
            <div className="hs-dlg-preview-box">
              {wt ? (
                <WidgetFrame title={def.title || wt.label}>
                  <WidgetBoundary resetKey={JSON.stringify(def)}>
                    <wt.component def={def} range={range} />
                  </WidgetBoundary>
                </WidgetFrame>
              ) : (
                <div className="hs-state">Unknown widget type</div>
              )}
            </div>
          </div>
        </div>
      )}
    </DashboardModal>
  );
}

function TypePicker({ onPick }: { onPick: (t: WidgetType) => void }) {
  return (
    <div className="hs-type-grid">
      {listWidgets().map((t) => (
        <button key={t.type} className="hs-type-card" onClick={() => onPick(t)}>
          <strong>{t.label}</strong>
          <span className="muted">{t.description}</span>
          <span className="muted small">
            {t.maxTags === 0 ? 'no tags' : t.maxTags === undefined ? 'any number of tags' : `up to ${t.maxTags} tag${t.maxTags === 1 ? '' : 's'}`}
          </span>
        </button>
      ))}
    </div>
  );
}

const ALL = '';
const VIRTUAL = '\u0000virtual';

export function TagPicker({ tags, error, selected, max, onChange }: { tags: Tag[] | undefined; error?: string; selected: string[]; max?: number; onChange: (keys: string[]) => void }) {
  const [search, setSearch] = useState('');
  const [group, setGroup] = useState(ALL);
  const groups = useMemo(() => [...new Set((tags ?? []).map((t) => t.grp))].sort(), [tags]);
  const byKey = useMemo(() => new Map((tags ?? []).map((t) => [t.key, t])), [tags]);
  const hasVirtual = (tags ?? []).some((t) => t.source === 'virtual');
  const q = search.trim().toLowerCase();
  const shown = useMemo(
    () =>
      (tags ?? []).filter((t) => {
        if (group === VIRTUAL ? t.source !== 'virtual' : group !== ALL && t.grp !== group) return false;
        if (!q) return true;
        return t.key.toLowerCase().includes(q) || t.name.toLowerCase().includes(q) || t.unit.toLowerCase().includes(q);
      }),
    [tags, group, q],
  );
  // Reset the search when the picker is reused for another widget type.
  useEffect(() => setSearch(''), [max]);

  const full = max !== undefined && selected.length >= max;
  const toggle = (key: string) => {
    if (selected.includes(key)) onChange(selected.filter((k) => k !== key));
    else if (max === 1) onChange([key]);
    else if (!full) onChange([...selected, key]);
  };
  const move = (i: number, d: number) => {
    const j = i + d;
    if (j < 0 || j >= selected.length) return;
    const next = [...selected];
    [next[i], next[j]] = [next[j], next[i]];
    onChange(next);
  };

  return (
    <div className="hs-tagpicker">
      <div className="hs-dlg-row">
        <label style={{ flex: 2 }}>
          Tags {max !== undefined && <span className="small">({selected.length}/{max})</span>}
          <input type="search" placeholder="Search key, name or unit…" value={search} onChange={(e) => setSearch(e.target.value)} />
        </label>
        <label style={{ flex: 1 }}>
          Group
          <select value={group} onChange={(e) => setGroup(e.target.value)}>
            <option value={ALL}>All groups</option>
            {hasVirtual && <option value={VIRTUAL}>Virtual tags</option>}
            {groups.map((g) => (
              <option key={g} value={g}>
                {g}
              </option>
            ))}
          </select>
        </label>
      </div>
      {selected.length > 0 && (
        <div className="hs-chips">
          {selected.map((k, i) => {
            const t = byKey.get(k);
            return (
              <span key={k} className="hs-chip" title={t ? `${t.name} (${t.unit || 'no unit'})` : 'Unknown tag'}>
                {selected.length > 1 && (
                  <button className="link" disabled={i === 0} onClick={() => move(i, -1)} aria-label={`Move ${k} left`}>
                    ‹
                  </button>
                )}
                <span className={t ? undefined : 'error'}>{k}</span>
                {selected.length > 1 && (
                  <button className="link" disabled={i === selected.length - 1} onClick={() => move(i, 1)} aria-label={`Move ${k} right`}>
                    ›
                  </button>
                )}
                <button className="link" onClick={() => toggle(k)} aria-label={`Remove ${k}`}>
                  ✕
                </button>
              </span>
            );
          })}
        </div>
      )}
      <div className="hs-taglist">
        {error && <div className="error">{error}</div>}
        {!tags && !error && <div className="muted">Loading tags…</div>}
        {tags && shown.length === 0 && <div className="muted">No matching tags</div>}
        {shown.map((t) => {
          const on = selected.includes(t.key);
          return (
            <label key={t.id} className={`hs-tagrow${!t.enabled ? ' off' : ''}`}>
              <input type={max === 1 ? 'radio' : 'checkbox'} checked={on} disabled={!on && full && max !== 1} onChange={() => toggle(t.key)} />
              <span className="hs-tagname">
                {t.name}
                {t.source === 'virtual' && <span className="hs-badge">virtual</span>}
                {!t.enabled && <span className="hs-badge">disabled</span>}
              </span>
              <code className="muted">{t.key}</code>
              <span className="muted">{t.unit}</span>
            </label>
          );
        })}
      </div>
    </div>
  );
}
