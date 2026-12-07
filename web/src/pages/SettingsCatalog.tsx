import { type FormEvent, Fragment, useEffect, useMemo, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { api, ApiError } from '../api/client';
import { useAsync } from '../api/hooks';
import type { Tag } from '../api/types';
import {
  type CatalogTag,
  DTYPES,
  errMsg,
  fmtNum,
  KINDS,
  type NewTag,
  settingsApi,
  type TestReadResult,
} from './SettingsApi';
import { type RegisterPrefill, TestBadge, verifyApi } from './SettingsVerify';

interface Draft {
  name: string;
  unit: string;
  scale: string;
  kind: Tag['kind'];
}

type ReadState = { loading: true } | { result: TestReadResult } | { error: string };

function fcLabel(fc: number) {
  return fc === 3 ? 'H' : 'I';
}

function hex(w: number) {
  return '0x' + w.toString(16).toUpperCase().padStart(4, '0');
}

function TestReadView({ st }: { st: ReadState }) {
  if ('loading' in st) return <span className="muted">Reading…</span>;
  if ('error' in st) return <span className="error">{st.error}</span>;
  const r = st.result;
  return (
    <span>
      fc{r.fc} {r.address}+{r.count}: words [{r.words.join(', ')}] ({r.words.map(hex).join(' ')})
      {r.raw !== null && (
        <>
          {' '}
          → raw {fmtNum(r.raw)} → <strong>{fmtNum(r.value, 3)}</strong>
        </>
      )}{' '}
      <span className="muted">({r.ms} ms)</span>
      {r.simulated && (
        <>
          {' '}
          <span className="badge test-warn" title="The collector is in simulator mode: this value is made up, not read from the inverter">
            simulated
          </span>
        </>
      )}
    </span>
  );
}

function AddRegisterForm({
  groups,
  onAdded,
  prefill,
}: {
  groups: string[];
  onAdded: () => void;
  prefill?: RegisterPrefill;
}) {
  const blank: NewTag = {
    key: '',
    name: '',
    grp: 'custom',
    address: 0,
    fc: 4,
    dtype: 'u16',
    scale: 1,
    unit: '',
    kind: 'gauge',
    enabled: false,
    description: '',
  };
  const [t, setT] = useState<NewTag>(blank);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | undefined>();
  const [read, setRead] = useState<ReadState | undefined>();
  const formRef = useRef<HTMLFormElement>(null);
  const autoKey = useRef('');
  // Unit 12: "Add as register" from the discovery scan pre-fills the address and function.
  useEffect(() => {
    if (!prefill) return;
    const key = `reg_${prefill.fc}_${prefill.address}`;
    // Replace the key only if the user has not typed their own.
    setT((x) => ({ ...x, address: prefill.address, fc: prefill.fc, key: !x.key || x.key === autoKey.current ? key : x.key }));
    autoKey.current = key;
    setMsg(undefined);
    setRead(undefined);
    formRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
  }, [prefill]);
  const set = <K extends keyof NewTag>(k: K, v: NewTag[K]) => {
    setT((x) => ({ ...x, [k]: v }));
    setMsg(undefined);
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    try {
      const created = await settingsApi.createTag({ ...t, key: t.key.trim(), name: t.name.trim() });
      setMsg({ ok: true, text: `Added ${created.key} (id ${created.id}).` });
      setT(blank);
      setRead(undefined);
      onAdded();
    } catch (err) {
      setMsg({ ok: false, text: errMsg(err) });
    } finally {
      setBusy(false);
    }
  };

  const testRead = async () => {
    setRead({ loading: true });
    try {
      const result = await settingsApi.testRead({ address: t.address, fc: t.fc, dtype: t.dtype, scale: t.scale });
      setRead({ result });
    } catch (err) {
      setRead({ error: errMsg(err) });
    }
  };

  return (
    <form className="card" onSubmit={submit} ref={formRef}>
      <h2>Add register</h2>
      <p className="muted small">
        New registers are polled with the others once enabled. Use Test read first: an address the inverter does not
        support makes the whole poll fail. Test reads are done by the collector over its own connection.
      </p>
      <div className="settings-fields">
        <label>
          Key
          <input value={t.key} placeholder="e.g. eps_power" pattern="[a-z_][a-z0-9_]*" required onChange={(e) => set('key', e.target.value.toLowerCase())} />
        </label>
        <label>
          Name
          <input value={t.name} required onChange={(e) => set('name', e.target.value)} />
        </label>
        <label>
          Group
          <input value={t.grp} list="settings-groups" required onChange={(e) => set('grp', e.target.value)} />
          <datalist id="settings-groups">
            {groups.map((g) => (
              <option key={g} value={g} />
            ))}
          </datalist>
        </label>
        <label>
          Address
          <input type="number" min={0} max={65499} value={t.address} onChange={(e) => set('address', Number(e.target.value))} />
        </label>
        <label>
          Function
          <select value={t.fc} onChange={(e) => set('fc', Number(e.target.value))}>
            <option value={4}>04 input</option>
            <option value={3}>03 holding</option>
          </select>
        </label>
        <label>
          Type
          <select value={t.dtype} onChange={(e) => set('dtype', e.target.value as Tag['dtype'])}>
            {DTYPES.map((d) => (
              <option key={d}>{d}</option>
            ))}
          </select>
        </label>
        <label>
          Scale
          <input type="number" step="any" value={t.scale} onChange={(e) => set('scale', Number(e.target.value))} />
        </label>
        <label>
          Unit
          <input value={t.unit} onChange={(e) => set('unit', e.target.value)} />
        </label>
        <label>
          Kind
          <select value={t.kind} onChange={(e) => set('kind', e.target.value as Tag['kind'])}>
            {KINDS.map((k) => (
              <option key={k}>{k}</option>
            ))}
          </select>
        </label>
        <label className="wide">
          Description
          <input value={t.description} onChange={(e) => set('description', e.target.value)} />
        </label>
      </div>
      <label className="check">
        <input type="checkbox" checked={t.enabled} onChange={(e) => set('enabled', e.target.checked)} />
        Enabled (poll this register)
      </label>
      <div className="toolbar" style={{ marginBottom: 0 }}>
        <button className="primary" type="submit" disabled={busy}>
          Add register
        </button>
        <button type="button" onClick={testRead}>
          Test read
        </button>
        {msg && <span className={msg.ok ? 'muted' : 'error'}>{msg.text}</span>}
      </div>
      {read && (
        <p className="mono small">
          <TestReadView st={read} />
        </p>
      )}
    </form>
  );
}

export default function RegisterCatalog({ verifyStamp, prefill }: { verifyStamp?: number; prefill?: RegisterPrefill } = {}) {
  const tags = useAsync(() => settingsApi.tags(), []);
  // Unit 12: last device verification result per tag (badge in the Status column).
  const tests = useAsync(() => verifyApi.results(), [verifyStamp]);
  const testById = useMemo(() => new Map((tests.data?.tags ?? []).map((x) => [x.id, x])), [tests.data]);
  const latest = useAsync(() => api.latest(), [], 10_000);
  const [filter, setFilter] = useState('');
  const [group, setGroup] = useState('');
  const [onlyEnabled, setOnlyEnabled] = useState(false);
  const [editing, setEditing] = useState<{ id: number; draft: Draft } | undefined>();
  const [reads, setReads] = useState<Record<number, ReadState>>({});
  const [rowError, setRowError] = useState<{ id: number; text: string } | undefined>();
  const [busyId, setBusyId] = useState<number | undefined>();

  const latestById = useMemo(() => {
    const m = new Map<number, number>();
    for (const l of latest.data ?? []) m.set(l.tag_id, l.value);
    return m;
  }, [latest.data]);

  const groups = useMemo(() => [...new Set((tags.data ?? []).map((t) => t.grp))].sort(), [tags.data]);

  const grouped = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const rows = (tags.data ?? []).filter(
      (t) =>
        (!group || t.grp === group) &&
        (!onlyEnabled || t.enabled) &&
        (!q ||
          t.key.includes(q) ||
          t.name.toLowerCase().includes(q) ||
          t.description.toLowerCase().includes(q) ||
          String(t.address) === q),
    );
    const m = new Map<string, CatalogTag[]>();
    for (const t of rows) {
      const list = m.get(t.grp) ?? [];
      list.push(t);
      m.set(t.grp, list);
    }
    return [...m.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [tags.data, filter, group, onlyEnabled]);

  const replace = (t: CatalogTag) => tags.setData((list) => list?.map((x) => (x.id === t.id ? t : x)));

  const patch = async (t: CatalogTag, body: Parameters<typeof settingsApi.updateTag>[1]) => {
    setBusyId(t.id);
    setRowError(undefined);
    try {
      replace(await settingsApi.updateTag(t.id, body));
      return true;
    } catch (err) {
      setRowError({ id: t.id, text: errMsg(err) });
      return false;
    } finally {
      setBusyId(undefined);
    }
  };

  const saveEdit = async (t: CatalogTag) => {
    if (!editing) return;
    const d = editing.draft;
    const scale = Number(d.scale);
    if (!Number.isFinite(scale) || scale === 0) {
      setRowError({ id: t.id, text: 'scale must be a non-zero number' });
      return;
    }
    const body: Parameters<typeof settingsApi.updateTag>[1] = {};
    if (d.name !== t.name) body.name = d.name;
    if (d.unit !== t.unit) body.unit = d.unit;
    if (scale !== t.scale) body.scale = scale;
    if (d.kind !== t.kind) body.kind = d.kind;
    if (Object.keys(body).length === 0 || (await patch(t, body))) setEditing(undefined);
  };

  const testRead = async (t: CatalogTag) => {
    setReads((r) => ({ ...r, [t.id]: { loading: true } }));
    try {
      const result = await settingsApi.testRead({ tag_id: t.id });
      setReads((r) => ({ ...r, [t.id]: { result } }));
    } catch (err) {
      setReads((r) => ({ ...r, [t.id]: { error: errMsg(err) } }));
    }
  };

  const remove = async (t: CatalogTag) => {
    if (!window.confirm(`Delete ${t.key}? Its samples are kept until rollover.`)) return;
    setRowError(undefined);
    try {
      try {
        await settingsApi.deleteTag(t.id);
      } catch (err) {
        // Catalog (registers.yaml) tags need an explicit second confirmation.
        if (!(err instanceof ApiError && err.status === 400 && err.message.includes('registers.yaml'))) throw err;
        if (!window.confirm(err.message.replace('pass ?force=true to delete anyway', 'press OK to delete anyway'))) return;
        await settingsApi.deleteTag(t.id, true);
      }
      tags.setData((list) => list?.filter((x) => x.id !== t.id));
    } catch (err) {
      setRowError({ id: t.id, text: errMsg(err) });
    }
  };

  const total = tags.data?.length ?? 0;
  const enabled = tags.data?.filter((t) => t.enabled).length ?? 0;

  return (
    <>
      <div className="card">
        <h2>Register catalog</h2>
        <p className="muted small">
          {total} tags, {enabled} enabled. Entries come from <code>registers.yaml</code>; edits made here are kept across
          restarts (marked <em>edited</em>). <span className="badge ok">verified</span> registers were tested on this
          inverter; the others are from the Growatt protocol and should be checked with Test read.
        </p>
        <div className="toolbar">
          <input placeholder="Search key, name, address…" value={filter} onChange={(e) => setFilter(e.target.value)} />
          <select value={group} onChange={(e) => setGroup(e.target.value)}>
            <option value="">All groups</option>
            {groups.map((g) => (
              <option key={g}>{g}</option>
            ))}
          </select>
          <label className="check">
            <input type="checkbox" checked={onlyEnabled} onChange={(e) => setOnlyEnabled(e.target.checked)} />
            Enabled only
          </label>
          <button onClick={() => tags.reload()}>Refresh</button>
        </div>
        {tags.error && <p className="error">{tags.error}</p>}
        {tags.loading && !tags.data && <p className="muted">Loading…</p>}
        <div className="table-scroll">
          <table className="catalog">
            <thead>
              <tr>
                <th>On</th>
                <th>Key</th>
                <th>Name</th>
                <th>Register</th>
                <th>Scale</th>
                <th>Unit</th>
                <th>Kind</th>
                <th>Status</th>
                <th className="num">Latest</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {grouped.map(([grp, rows]) => (
                <Fragment key={grp}>
                  <tr className="group-row">
                    <td colSpan={10}>
                      {grp} <span className="muted">({rows.length})</span>
                    </td>
                  </tr>
                  {rows.map((t) => {
                    const isVirtual = t.source === 'virtual';
                    const ed = editing?.id === t.id ? editing.draft : undefined;
                    const setDraft = (p: Partial<Draft>) =>
                      setEditing((e) => (e && e.id === t.id ? { id: e.id, draft: { ...e.draft, ...p } } : e));
                    const v = latestById.get(t.id);
                    const read = reads[t.id];
                    return (
                      <Fragment key={t.id}>
                        <tr className={t.enabled ? '' : 'disabled-row'} title={t.description || undefined}>
                          <td>
                            <input
                              type="checkbox"
                              checked={t.enabled}
                              disabled={busyId === t.id}
                              onChange={(e) => patch(t, { enabled: e.target.checked })}
                              aria-label={`Enable ${t.key}`}
                            />
                          </td>
                          <td className="mono">{t.key}</td>
                          <td>{ed ? <input value={ed.name} onChange={(e) => setDraft({ name: e.target.value })} /> : t.name}</td>
                          <td className="mono">
                            {isVirtual ? (
                              <span className="muted">virtual</span>
                            ) : (
                              <>
                                {fcLabel(t.fc)}
                                {t.address} {t.dtype}
                              </>
                            )}
                          </td>
                          <td className="mono">
                            {ed ? (
                              <input className="narrow" value={ed.scale} onChange={(e) => setDraft({ scale: e.target.value })} />
                            ) : (
                              t.scale
                            )}
                          </td>
                          <td>{ed ? <input className="narrow" value={ed.unit} onChange={(e) => setDraft({ unit: e.target.value })} /> : t.unit}</td>
                          <td>
                            {ed ? (
                              <select value={ed.kind} onChange={(e) => setDraft({ kind: e.target.value as Tag['kind'] })}>
                                {KINDS.map((k) => (
                                  <option key={k}>{k}</option>
                                ))}
                              </select>
                            ) : (
                              t.kind
                            )}
                          </td>
                          <td>
                            {t.verified ? <span className="badge ok">verified</span> : !isVirtual && <span className="badge">unverified</span>}{' '}
                            {t.user_modified && <span className="badge edited">edited</span>}{' '}
                            {testById.has(t.id) && <TestBadge t={testById.get(t.id)!} />}
                          </td>
                          <td className="num mono">
                            {v === undefined ? <span className="muted">—</span> : `${fmtNum(v)} ${t.unit}`}
                          </td>
                          <td className="actions">
                            {isVirtual ? (
                              <Link to="/virtual">Edit in Virtual tags</Link>
                            ) : ed ? (
                              <>
                                <button className="primary" disabled={busyId === t.id} onClick={() => saveEdit(t)}>
                                  Save
                                </button>
                                <button onClick={() => setEditing(undefined)}>Cancel</button>
                              </>
                            ) : (
                              <>
                                <button
                                  onClick={() =>
                                    setEditing({ id: t.id, draft: { name: t.name, unit: t.unit, scale: String(t.scale), kind: t.kind } })
                                  }
                                >
                                  Edit
                                </button>
                                <button onClick={() => testRead(t)}>Test read</button>
                                {t.user_modified && (
                                  <button
                                    title="Discard UI edits: registers.yaml applies again on the next restart"
                                    onClick={() => patch(t, { user_modified: false })}
                                  >
                                    Use yaml
                                  </button>
                                )}
                                <button className="danger" onClick={() => remove(t)}>
                                  Delete
                                </button>
                              </>
                            )}
                          </td>
                        </tr>
                        {(read || rowError?.id === t.id) && (
                          <tr className="detail-row">
                            <td />
                            <td colSpan={9} className="mono small">
                              {rowError?.id === t.id && <div className="error">{rowError.text}</div>}
                              {read && <TestReadView st={read} />}
                            </td>
                          </tr>
                        )}
                      </Fragment>
                    );
                  })}
                </Fragment>
              ))}
            </tbody>
          </table>
        </div>
        {tags.data && grouped.length === 0 && <p className="muted">No tags match.</p>}
      </div>
      <AddRegisterForm groups={groups} onAdded={() => tags.reload()} prefill={prefill} />
    </>
  );
}
