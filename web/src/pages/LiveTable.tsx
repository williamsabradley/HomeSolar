// Sortable, searchable table of every latest value (modbus and virtual tags) with its age.
import { useEffect, useMemo, useState } from 'react';
import type { Latest, Tag } from '../api/types';
import { formatAge, formatValue } from '../widgets/lib/format';
import type { LatestMap } from './LiveData';

type SortKey = 'key' | 'name' | 'grp' | 'value' | 'age';

export function sortRows(rows: (Latest & { grp: string })[], by: SortKey, asc: boolean): (Latest & { grp: string })[] {
  const dir = asc ? 1 : -1;
  const cmp = (a: Latest & { grp: string }, b: Latest & { grp: string }): number => {
    switch (by) {
      case 'value':
        return a.value - b.value;
      case 'age':
        // Older first when ascending by age.
        return Date.parse(a.ts) - Date.parse(b.ts);
      default:
        return a[by].localeCompare(b[by]);
    }
  };
  return [...rows].sort((a, b) => cmp(a, b) * dir || a.key.localeCompare(b.key));
}

export default function LiveTable({ values, meta }: { values: LatestMap; meta?: Map<string, Tag> }) {
  const [q, setQ] = useState('');
  const [by, setBy] = useState<SortKey>('grp');
  const [asc, setAsc] = useState(true);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);

  const rows = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const all = [...values.values()].map((v) => ({ ...v, grp: meta?.get(v.key)?.grp ?? '' }));
    const hit = needle
      ? all.filter((r) => `${r.key} ${r.name} ${r.grp} ${r.unit}`.toLowerCase().includes(needle))
      : all;
    return sortRows(hit, by, asc);
  }, [values, meta, q, by, asc]);

  const head = (k: SortKey, label: string, num = false) => (
    <th
      className={num ? 'num' : undefined}
      onClick={() => {
        if (by === k) setAsc(!asc);
        else {
          setBy(k);
          setAsc(true);
        }
      }}
      aria-sort={by === k ? (asc ? 'ascending' : 'descending') : 'none'}
    >
      {label}
      {by === k ? (asc ? ' ▲' : ' ▼') : ''}
    </th>
  );

  return (
    <div className="card live-table">
      <div className="live-table-head">
        <h2>All values</h2>
        <input type="search" placeholder="Search tags…" value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search tags" />
        <span className="muted">
          {rows.length} / {values.size}
        </span>
      </div>
      <div className="live-table-scroll">
        <table>
          <thead>
            <tr>
              {head('name', 'Name')}
              {head('key', 'Key')}
              {head('grp', 'Group')}
              {head('value', 'Value', true)}
              {head('age', 'Age', true)}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => {
              const virtual = meta?.get(r.key)?.source === 'virtual';
              const ageS = (now - Date.parse(r.ts)) / 1000;
              return (
                <tr key={r.key}>
                  <td>
                    {r.name}
                    {virtual && <span className="live-chip">virtual</span>}
                    <div className="live-key-sub muted mono">{r.key}</div>
                  </td>
                  <td className="muted mono">{r.key}</td>
                  <td className="muted">{r.grp}</td>
                  <td className="num">{formatValue(r.value, r.unit, meta?.get(r.key)?.kind === 'state' ? 0 : undefined)}</td>
                  <td className={`num${ageS > 300 ? ' stale' : ''}`} title={new Date(r.ts).toLocaleString()}>
                    {formatAge(r.ts, now)}
                  </td>
                </tr>
              );
            })}
            {rows.length === 0 && (
              <tr>
                <td colSpan={5} className="muted">
                  {values.size === 0 ? 'No values yet.' : 'No tag matches.'}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
