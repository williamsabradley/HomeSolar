// Unit 10: editor for user-defined threshold rules (settings key `event_rules`).
import { useMemo, useState } from 'react';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';
import type { Tag } from '../api/types';
import { errMsg, eventsApi, type Op, OPS, type Rule, ruleError, type Severity, SEVERITIES } from './EventsApi';
import { SeverityChip } from './EventsHistory';

const EMPTY: Rule = { id: '', tag: '', op: '>', value: 0, for_s: 30, severity: 'warning', message: '', enabled: true };

function RuleForm({
  initial,
  tags,
  onSave,
  onCancel,
}: {
  initial: Rule;
  tags: Tag[];
  onSave: (r: Rule) => Promise<void>;
  onCancel: () => void;
}) {
  const [r, setR] = useState<Rule>(initial);
  const [value, setValue] = useState(String(initial.value));
  const [forS, setForS] = useState(String(initial.for_s));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | undefined>();
  const keys = useMemo(() => new Set(tags.map((t) => t.key)), [tags]);
  const groups = useMemo(() => {
    const m = new Map<string, Tag[]>();
    for (const t of [...tags].sort((a, b) => a.grp.localeCompare(b.grp) || a.name.localeCompare(b.name))) {
      m.set(t.grp, [...(m.get(t.grp) ?? []), t]);
    }
    return [...m.entries()];
  }, [tags]);
  const unit = tags.find((t) => t.key === r.tag)?.unit ?? '';

  const submit = async () => {
    const rule: Rule = { ...r, value: value.trim() === '' ? NaN : Number(value), for_s: forS.trim() === '' ? NaN : Number(forS) };
    const e = ruleError(rule, keys);
    if (e) return setErr(e);
    setBusy(true);
    setErr(undefined);
    try {
      await onSave(rule);
    } catch (x) {
      setErr(errMsg(x));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="ev-rule-form">
      <div className="ev-rule-fields">
        <label>
          Tag
          <select value={r.tag} onChange={(e) => setR({ ...r, tag: e.target.value })}>
            <option value="">— pick a tag —</option>
            {groups.map(([g, ts]) => (
              <optgroup key={g} label={g}>
                {ts.map((t) => (
                  <option key={t.key} value={t.key}>
                    {t.name} ({t.key})
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        </label>
        <label>
          Condition
          <select value={r.op} onChange={(e) => setR({ ...r, op: e.target.value as Op })}>
            {OPS.map((o) => (
              <option key={o} value={o}>
                {o}
              </option>
            ))}
          </select>
        </label>
        <label>
          Value{unit && ` (${unit})`}
          <input type="number" step="any" value={value} onChange={(e) => setValue(e.target.value)} />
        </label>
        <label>
          For (s)
          <input type="number" min={0} max={86400} step={1} value={forS} onChange={(e) => setForS(e.target.value)} />
        </label>
        <label>
          Severity
          <select value={r.severity} onChange={(e) => setR({ ...r, severity: e.target.value as Severity })}>
            {SEVERITIES.map((s) => (
              <option key={s} value={s}>
                {s}
              </option>
            ))}
          </select>
        </label>
        <label className="ev-rule-msg">
          Message (optional; {'{value}'}, {'{threshold}'}, {'{tag}'} are filled in)
          <input value={r.message} maxLength={200} placeholder="e.g. Solar output high: {value} W" onChange={(e) => setR({ ...r, message: e.target.value })} />
        </label>
        <label className="ev-inline">
          <input type="checkbox" checked={r.enabled} onChange={(e) => setR({ ...r, enabled: e.target.checked })} /> Enabled
        </label>
      </div>
      <p className="muted ev-hint">
        Raised when the condition holds for the whole duration; cleared once it has been false for the same duration.
      </p>
      {err && <p className="error">{err}</p>}
      <div className="toolbar">
        <button className="primary" onClick={submit} disabled={busy}>
          Save rule
        </button>
        <button onClick={onCancel} disabled={busy}>
          Cancel
        </button>
      </div>
    </div>
  );
}

export default function EventsRules() {
  const rules = useAsync(() => eventsApi.rules(), []);
  const tags = useAsync(() => api.tags(), []);
  // Index being edited; -1 = new rule; undefined = none.
  const [editing, setEditing] = useState<number | undefined>();
  const [err, setErr] = useState<string | undefined>();
  const list = rules.data ?? [];
  const tagList = tags.data ?? [];
  const tagName = (key: string) => tagList.find((t) => t.key === key)?.name ?? key;
  const unit = (key: string) => tagList.find((t) => t.key === key)?.unit ?? '';

  const save = async (next: Rule[]) => {
    const saved = await eventsApi.saveRules(next);
    rules.setData(saved);
  };
  const saveOne = async (r: Rule) => {
    const next = editing === -1 || editing === undefined ? [...list, r] : list.map((x, i) => (i === editing ? r : x));
    await save(next);
    setEditing(undefined);
  };
  const remove = async (i: number) => {
    if (!window.confirm(`Delete the rule on ${tagName(list[i].tag)}?`)) return;
    setErr(undefined);
    try {
      await save(list.filter((_, j) => j !== i));
    } catch (e) {
      setErr(errMsg(e));
    }
  };
  const toggle = async (i: number) => {
    setErr(undefined);
    try {
      await save(list.map((x, j) => (j === i ? { ...x, enabled: !x.enabled } : x)));
    } catch (e) {
      setErr(errMsg(e));
    }
  };

  return (
    <section className="card">
      <div className="ev-head">
        <h2>Alert rules</h2>
        {editing === undefined && (
          <button onClick={() => setEditing(-1)} disabled={!tags.data}>
            + Add rule
          </button>
        )}
      </div>
      {(rules.error || tags.error || err) && <p className="error">{rules.error ?? tags.error ?? err}</p>}
      {editing !== undefined && (
        <RuleForm
          key={editing}
          initial={editing === -1 ? EMPTY : list[editing]}
          tags={tagList}
          onSave={saveOne}
          onCancel={() => setEditing(undefined)}
        />
      )}
      <div className="ev-table-wrap">
        <table className="ev-table ev-cards">
          <thead>
            <tr>
              <th>Rule</th>
              <th>For</th>
              <th>Severity</th>
              <th>Message</th>
              <th>On</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {list.map((r, i) => (
              <tr key={r.id || i} className={r.enabled ? undefined : 'ev-off'}>
                <td className="ev-msg">
                  {tagName(r.tag)} <code>{r.op}</code> {r.value}
                  {unit(r.tag) && ` ${unit(r.tag)}`}
                </td>
                <td className="ev-nowrap" data-label="For">
                  {r.for_s} s
                </td>
                <td data-label="Severity">
                  <SeverityChip severity={r.severity} />
                </td>
                <td className="ev-msg" data-label="Message">
                  {r.message || <span className="muted">(generated)</span>}
                </td>
                <td data-label="Enabled">
                  <input type="checkbox" checked={r.enabled} onChange={() => toggle(i)} aria-label="Enabled" />
                </td>
                <td className="ev-nowrap">
                  <button className="link" onClick={() => setEditing(i)} disabled={editing !== undefined}>
                    Edit
                  </button>{' '}
                  <button className="link danger" onClick={() => remove(i)} disabled={editing !== undefined}>
                    Delete
                  </button>
                </td>
              </tr>
            ))}
            {!rules.loading && list.length === 0 && (
              <tr>
                <td colSpan={6} className="muted">
                  No rules yet. Built-in checks (faults, derating, collector, temperature, grid limits) always run.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </section>
  );
}
