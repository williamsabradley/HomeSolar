// Create/edit form for a virtual tag: expression editor with live validation, tag picker,
// function reference and examples.
import { type FormEvent, useEffect, useMemo, useRef, useState } from 'react';
import type { Tag } from '../api/types';
import {
  errMsg,
  EXAMPLES,
  fmtValue,
  FUNCTION_HELP,
  KINDS,
  type ValidateResult,
  type VirtualDraft,
  type VirtualTag,
  virtualsApi,
} from './VirtualTagsApi';

const blank: VirtualDraft = {
  key: '',
  name: '',
  unit: '',
  grp: 'virtual',
  kind: 'gauge',
  expression: '',
  enabled: true,
  description: '',
};

function draftOf(v: VirtualTag): VirtualDraft {
  return {
    key: v.key,
    name: v.name,
    unit: v.unit,
    grp: v.grp,
    kind: v.kind,
    expression: v.expression ?? '',
    enabled: v.enabled,
    description: v.description,
  };
}

/** Expression with a caret under the error position. */
function ErrorPointer({ expression, position }: { expression: string; position: number }) {
  // Show the line holding the error (expressions may span lines).
  const before = expression.slice(0, position);
  const lineStart = before.lastIndexOf('\n') + 1;
  const lineEnd = expression.indexOf('\n', position);
  const line = expression.slice(lineStart, lineEnd === -1 ? undefined : lineEnd);
  const col = position - lineStart;
  return (
    <pre className="vt-pointer">
      {line || ' '}
      {'\n'}
      {' '.repeat(col)}^
    </pre>
  );
}

function TagPicker({ tags, onPick }: { tags: Tag[]; onPick: (key: string) => void }) {
  const [q, setQ] = useState('');
  const shown = useMemo(() => {
    const s = q.trim().toLowerCase();
    return tags
      .filter((t) => !s || t.key.includes(s) || t.name.toLowerCase().includes(s) || t.grp.toLowerCase().includes(s))
      .slice(0, 200);
  }, [tags, q]);
  return (
    <div className="vt-picker">
      <input placeholder="Search tags…" value={q} onChange={(e) => setQ(e.target.value)} />
      <div className="vt-picker-list">
        {shown.map((t) => (
          <button
            type="button"
            key={t.id}
            className="vt-chip"
            title={`${t.name}${t.unit ? ` (${t.unit})` : ''}${t.enabled ? '' : ' — disabled'}`}
            onClick={() => onPick(t.key)}
          >
            <code>{t.key}</code>
            {t.source === 'virtual' && <span className="muted"> ƒ</span>}
            {!t.enabled && <span className="muted"> (off)</span>}
          </button>
        ))}
        {shown.length === 0 && <span className="muted">No matching tags.</span>}
      </div>
    </div>
  );
}

export default function VirtualTagsEditor({
  editing,
  tags,
  onSaved,
  onCancel,
}: {
  /** The tag being edited, or null to create a new one. */
  editing: VirtualTag | null;
  tags: Tag[];
  onSaved: (v: VirtualTag) => void;
  onCancel: () => void;
}) {
  const [d, setD] = useState<VirtualDraft>(editing ? draftOf(editing) : blank);
  const [check, setCheck] = useState<ValidateResult | undefined>();
  const [checking, setChecking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | undefined>();
  const area = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    setD(editing ? draftOf(editing) : blank);
    setMsg(undefined);
  }, [editing]);

  // Debounced live validation.
  const selfKey = editing ? editing.key : d.key.trim();
  useEffect(() => {
    if (!d.expression.trim()) {
      setCheck(undefined);
      setChecking(false);
      return;
    }
    let cancelled = false;
    setChecking(true);
    const t = setTimeout(() => {
      virtualsApi
        .validate(d.expression, selfKey || undefined)
        .then((r) => !cancelled && setCheck(r))
        .catch((e: unknown) => !cancelled && setCheck({ ok: false, error: errMsg(e), refs: [] }))
        .finally(() => !cancelled && setChecking(false));
    }, 350);
    return () => {
      cancelled = true;
      clearTimeout(t);
    };
  }, [d.expression, selfKey]);

  const set = <K extends keyof VirtualDraft>(k: K, v: VirtualDraft[K]) => {
    setD((x) => ({ ...x, [k]: v }));
    setMsg(undefined);
  };

  const insert = (text: string) => {
    const el = area.current;
    const start = el?.selectionStart ?? d.expression.length;
    const end = el?.selectionEnd ?? d.expression.length;
    const next = d.expression.slice(0, start) + text + d.expression.slice(end);
    set('expression', next);
    requestAnimationFrame(() => {
      if (!el) return;
      el.focus();
      el.setSelectionRange(start + text.length, start + text.length);
    });
  };

  const gotoError = (pos: number) => {
    const el = area.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(pos, Math.min(pos + 1, d.expression.length));
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setMsg(undefined);
    try {
      const body = { ...d, key: d.key.trim(), name: d.name.trim() };
      const saved = editing ? await virtualsApi.update(editing.id, body) : await virtualsApi.create(body);
      onSaved(saved);
    } catch (err) {
      setMsg(errMsg(err));
    } finally {
      setBusy(false);
    }
  };

  const unitOf = (k: string) => tags.find((t) => t.key === k)?.unit;
  const candidates = useMemo(() => tags.filter((t) => t.key !== editing?.key), [tags, editing]);

  return (
    <form className="card vt-editor" onSubmit={submit}>
      <h2>{editing ? `Edit ${editing.key}` : 'New virtual tag'}</h2>
      <div className="vt-fields">
        <label>
          Key
          <input
            value={d.key}
            disabled={!!editing}
            onChange={(e) => set('key', e.target.value.toLowerCase())}
            placeholder="e.g. pv_kw"
            pattern="[a-z_][a-z0-9_]*"
            required
            title="lowercase letters, digits and _, not starting with a digit (cannot be changed later)"
          />
        </label>
        <label>
          Name
          <input value={d.name} onChange={(e) => set('name', e.target.value)} placeholder="PV power (kW)" required />
        </label>
        <label>
          Unit
          <input value={d.unit} onChange={(e) => set('unit', e.target.value)} placeholder="kW" />
        </label>
        <label>
          Group
          <input value={d.grp} onChange={(e) => set('grp', e.target.value)} required />
        </label>
        <label>
          Kind
          <select value={d.kind} onChange={(e) => set('kind', e.target.value as VirtualDraft['kind'])}>
            {KINDS.map((k) => (
              <option key={k}>{k}</option>
            ))}
          </select>
        </label>
        <label className="vt-inline">
          <input type="checkbox" checked={d.enabled} onChange={(e) => set('enabled', e.target.checked)} /> Enabled
        </label>
      </div>
      <label>
        Description
        <input value={d.description} onChange={(e) => set('description', e.target.value)} />
      </label>

      <div className="vt-expr-row">
        <div className="vt-expr">
          <label>
            Expression
            <textarea
              ref={area}
              rows={4}
              spellCheck={false}
              className="vt-code"
              value={d.expression}
              onChange={(e) => set('expression', e.target.value)}
              placeholder="e.g. pv_power * 0.001"
              required
            />
          </label>
          <div className="vt-check" aria-live="polite">
            {!d.expression.trim() ? (
              <span className="muted">Type an expression, or pick a tag or example.</span>
            ) : checking && !check ? (
              <span className="muted">Checking…</span>
            ) : check && !check.ok ? (
              <div>
                <span className="error">{check.error}</span>{' '}
                {check.position !== undefined && check.position !== null && (
                  <>
                    <button type="button" className="link" onClick={() => gotoError(check.position as number)}>
                      (at {check.position})
                    </button>
                    <ErrorPointer expression={d.expression} position={check.position} />
                  </>
                )}
              </div>
            ) : check ? (
              <div>
                <span className="vt-ok">✓ valid</span>
                {check.value !== null && check.value !== undefined ? (
                  <>
                    {' '}
                    — preview from latest values: <strong>{fmtValue(check.value, d.unit)}</strong>
                  </>
                ) : (
                  check.note && <span className="muted"> — {check.note}</span>
                )}
                {check.refs.length > 0 && (
                  <div className="muted">
                    Uses:{' '}
                    {check.refs.map((r) => (
                      <code key={r} className="vt-ref">
                        {r}
                        {unitOf(r) ? ` [${unitOf(r)}]` : ''}
                      </code>
                    ))}
                  </div>
                )}
                {check.warnings?.map((w) => (
                  <div key={w} className="vt-warn">
                    {w}
                  </div>
                ))}
              </div>
            ) : null}
          </div>
          <div className="toolbar vt-actions">
            <button className="primary" disabled={busy || (check !== undefined && !check.ok)}>
              {busy ? 'Saving…' : editing ? 'Save changes' : 'Create'}
            </button>
            <button type="button" onClick={onCancel}>
              Cancel
            </button>
            {msg && <span className="error">{msg}</span>}
          </div>
        </div>
        <div className="vt-side">
          <h3>Insert a tag</h3>
          <TagPicker tags={candidates} onPick={insert} />
        </div>
      </div>

      <details className="vt-help">
        <summary>Function reference and examples</summary>
        <div className="vt-help-grid">
          <table>
            <tbody>
              {FUNCTION_HELP.map(([f, h]) => (
                <tr key={f}>
                  <td>
                    <code>{f}</code>
                  </td>
                  <td className="muted">{h}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <div>
            <p className="muted">
              Reference tags by key. Values come from the same poll; a tag with no value that poll is skipped. The
              collector evaluates virtual tags in dependency order, so they may use other virtual tags (no cycles).
            </p>
            <ul className="vt-examples">
              {EXAMPLES.map((x) => (
                <li key={x.expr}>
                  <button
                    type="button"
                    className="link"
                    onClick={() => {
                      set('expression', x.expr);
                      if (!d.unit) set('unit', x.unit);
                      if (x.expr.startsWith('integral(')) set('kind', 'counter');
                    }}
                  >
                    <code>{x.expr}</code>
                  </button>{' '}
                  <span className="muted">{x.label}</span>
                </li>
              ))}
            </ul>
          </div>
        </div>
      </details>
    </form>
  );
}
