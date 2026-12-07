// Unit 12: device verification panel. The inverter's Modbus gateway accepts one client (the
// collector), so verification and discovery scans are queued as device requests that the
// collector runs between polls; this panel starts them and polls for the result.
import { type FormEvent, useEffect, useMemo, useRef, useState } from 'react';
import { get, post } from '../api/client';
import { useAsync } from '../api/hooks';
import { errMsg, fmtNum } from './SettingsApi';

export interface TagTest {
  id: number;
  key: string;
  name: string;
  grp: string;
  address: number;
  fc: number;
  dtype: string;
  scale: number;
  unit: string;
  kind: string;
  enabled: boolean;
  verified: boolean;
  last_test_at: string | null;
  last_test_ok: boolean | null;
  last_test_raw: number[] | null;
  last_test_value: number | null;
  last_test_error: string | null;
  warnings: string[];
}

export interface VerifySummary {
  total: number;
  ok: number;
  failed: number;
  failed_enabled: number;
  untested: number;
  warnings: number;
  tested_at: string | null;
  simulated: boolean | null;
}

export type RequestStatus = 'pending' | 'running' | 'done' | 'error';

export interface DeviceRequest<R = unknown> {
  id: number;
  kind: 'verify' | 'scan' | 'read';
  params: unknown;
  status: RequestStatus;
  result: R | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
}

export interface VerifyResults {
  summary: VerifySummary;
  last_request: DeviceRequest | null;
  tags: TagTest[];
}

export interface ScanResult {
  simulated: boolean;
  fc: number;
  start: number;
  count: number;
  words: number[];
  uncatalogued: { address: number; value: number }[];
  ms: number;
}

interface ErrorResult {
  error?: string;
}

export const verifyApi = {
  results: () => get<VerifyResults>('/registers/verify'),
  start: () => post<{ request_id: number }>('/registers/verify'),
  scan: (fc: number, start: number, count: number) => post<{ request_id: number }>('/registers/scan', { fc, start, count }),
  request: <R,>(id: number) => get<DeviceRequest<R>>(`/registers/requests/${id}`),
};

/** Register a newly discovered address: pre-fills the Add register form. */
export interface RegisterPrefill {
  fc: number;
  address: number;
  nonce: number;
}

type TestState = 'ok' | 'fail' | 'warn' | 'untested';

export function testState(t: Pick<TagTest, 'last_test_ok' | 'warnings'>): TestState {
  if (t.last_test_ok === null) return 'untested';
  if (!t.last_test_ok) return 'fail';
  return t.warnings.length ? 'warn' : 'ok';
}

export function TestBadge({ t }: { t: TagTest }) {
  const s = testState(t);
  const when = t.last_test_at ? `tested ${new Date(t.last_test_at).toLocaleString()}` : 'not tested on the device yet';
  const detail = t.last_test_error ?? t.warnings.join('; ');
  const title = detail ? `${when}: ${detail}` : when;
  const label = { ok: 'read OK', fail: 'read failed', warn: 'check value', untested: 'untested' }[s];
  return (
    <span className={`badge test-${s}`} title={title}>
      {label}
    </span>
  );
}

function hex(w: number) {
  return w.toString(16).toUpperCase().padStart(4, '0');
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Poll a device request until it finishes (or `alive()` turns false). */
async function waitFor<R>(id: number, alive: () => boolean, onStatus: (r: DeviceRequest<R>) => void): Promise<DeviceRequest<R>> {
  for (;;) {
    const r = await verifyApi.request<R>(id);
    if (!alive()) return r;
    onStatus(r);
    if (r.status === 'done' || r.status === 'error') return r;
    await sleep(1000);
  }
}

function statusText(r: DeviceRequest | undefined): string {
  if (!r) return '';
  if (r.status === 'pending') return 'Waiting for the collector to pick up the request (it runs between polls)…';
  if (r.status === 'running') return 'The collector is reading the registers…';
  return '';
}

function requestError(r: DeviceRequest<unknown>): string {
  const res = r.result as ErrorResult | null;
  return res?.error ?? 'request failed';
}

type Filter = 'all' | 'fail' | 'warn' | 'untested';

export default function DeviceVerification({
  onAddRegister,
  onVerified,
}: {
  onAddRegister: (p: Omit<RegisterPrefill, 'nonce'>) => void;
  onVerified: () => void;
}) {
  const results = useAsync(() => verifyApi.results(), []);
  const [running, setRunning] = useState<DeviceRequest | undefined>();
  const [verifyError, setVerifyError] = useState<string | undefined>();
  const [filter, setFilter] = useState<Filter>('all');
  const [onlyEnabled, setOnlyEnabled] = useState(false);
  const mounted = useRef(true);
  const resumed = useRef(false);
  // Set in the effect body too: StrictMode (dev) unmounts and remounts once.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const alive = () => mounted.current;

  const follow = async (id: number) => {
    setVerifyError(undefined);
    try {
      const r = await waitFor(id, alive, (r) => setRunning(r));
      if (!alive()) return;
      setRunning(undefined);
      if (r.status === 'error') setVerifyError(requestError(r));
      await results.reload();
      onVerified();
    } catch (err) {
      if (!alive()) return;
      setRunning(undefined);
      setVerifyError(errMsg(err));
    }
  };

  // Resume following a verification that is still in progress (e.g. after a page reload).
  useEffect(() => {
    const last = results.data?.last_request;
    if (resumed.current || !last) return;
    resumed.current = true;
    if (last.status === 'pending' || last.status === 'running') void follow(last.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [results.data]);

  const start = async () => {
    if (running) return;
    setVerifyError(undefined);
    const placeholder = (id: number): DeviceRequest => ({
      id,
      kind: 'verify',
      params: {},
      status: 'pending',
      result: null,
      created_at: new Date().toISOString(),
      started_at: null,
      finished_at: null,
    });
    setRunning(placeholder(0));
    try {
      const { request_id } = await verifyApi.start();
      setRunning(placeholder(request_id));
      await follow(request_id);
    } catch (err) {
      setRunning(undefined);
      setVerifyError(errMsg(err));
    }
  };

  const rows = useMemo(
    () =>
      (results.data?.tags ?? []).filter((t) => {
        if (onlyEnabled && !t.enabled) return false;
        const s = testState(t);
        return filter === 'all' || s === filter;
      }),
    [results.data, filter, onlyEnabled],
  );
  const sum = results.data?.summary;

  return (
    <div className="card">
      <h2>Device verification</h2>
      <p className="muted small">
        Reads every register in the catalog (enabled or not) from the inverter, one at a time, and checks the values look
        sane. The collector does the reads over its own connection between polls, because the inverter&apos;s Modbus
        gateway accepts only one client.
      </p>
      <div className="toolbar">
        <button className="primary" onClick={start} disabled={!!running}>
          {running ? 'Verifying…' : 'Verify all registers'}
        </button>
        {running && <span className="muted">{statusText(running)}</span>}
        {verifyError && <span className="error">{verifyError}</span>}
      </div>
      {results.error && <p className="error">{results.error}</p>}
      {sum && (
        <p className="verify-summary">
          <span className="badge test-ok">{sum.ok} OK</span> <span className="badge test-fail">{sum.failed} failed</span>{' '}
          <span className="badge test-warn">{sum.warnings} to check</span>{' '}
          <span className="badge test-untested">{sum.untested} untested</span>{' '}
          <span className="muted small">
            of {sum.total} registers
            {sum.failed_enabled > 0 && <strong className="error"> · {sum.failed_enabled} enabled register(s) failed</strong>}
            {sum.tested_at && <> · last tested {new Date(sum.tested_at).toLocaleString()}</>}
            {sum.simulated && <> · answered by the simulator (simulator mode)</>}
          </span>
        </p>
      )}
      {sum && sum.untested < sum.total && (
        <>
          <div className="toolbar">
            <select value={filter} onChange={(e) => setFilter(e.target.value as Filter)} aria-label="Result filter">
              <option value="all">All results</option>
              <option value="fail">Failed</option>
              <option value="warn">To check</option>
              <option value="untested">Untested</option>
            </select>
            <label className="check">
              <input type="checkbox" checked={onlyEnabled} onChange={(e) => setOnlyEnabled(e.target.checked)} />
              Enabled only
            </label>
          </div>
          <div className="table-scroll">
            <table className="catalog verify-table">
              <thead>
                <tr>
                  <th>Key</th>
                  <th>Name</th>
                  <th>Register</th>
                  <th>Type</th>
                  <th>Raw words</th>
                  <th className="num">Value</th>
                  <th>Result</th>
                  <th>Tested</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((t) => (
                  <tr key={t.id} className={t.enabled ? '' : 'disabled-row'}>
                    <td className="mono">{t.key}</td>
                    <td>{t.name}</td>
                    <td className="mono">
                      fc{t.fc === 3 ? 3 : 4} {t.address}
                    </td>
                    <td className="mono">{t.dtype}</td>
                    <td className="mono">{t.last_test_raw ? t.last_test_raw.map(hex).join(' ') : '—'}</td>
                    <td className="num mono">
                      {t.last_test_ok ? `${fmtNum(t.last_test_value, 3)} ${t.unit}` : '—'}
                    </td>
                    <td className="verify-result">
                      <TestBadge t={t} /> {t.last_test_error && <span className="error small">{t.last_test_error}</span>}
                      {t.warnings.length > 0 && <span className="small warn-text">{t.warnings.join('; ')}</span>}
                    </td>
                    <td className="small muted">{t.last_test_at ? new Date(t.last_test_at).toLocaleString() : '—'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {rows.length === 0 && <p className="muted">No registers match.</p>}
        </>
      )}
      <DiscoveryScan onAddRegister={onAddRegister} />
    </div>
  );
}

function DiscoveryScan({ onAddRegister }: { onAddRegister: (p: Omit<RegisterPrefill, 'nonce'>) => void }) {
  const [fc, setFc] = useState(4);
  const [start, setStart] = useState(3000);
  const [count, setCount] = useState(125);
  const [busy, setBusy] = useState<DeviceRequest | undefined>();
  const [error, setError] = useState<string | undefined>();
  const [result, setResult] = useState<ScanResult | undefined>();
  const mounted = useRef(true);
  // Set in the effect body too: StrictMode (dev) unmounts and remounts once.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setError(undefined);
    setResult(undefined);
    if (busy) return;
    setBusy({ id: 0, kind: 'scan', params: {}, status: 'pending', result: null, created_at: '', started_at: null, finished_at: null });
    try {
      const { request_id } = await verifyApi.scan(fc, start, count);
      const r = await waitFor<ScanResult>(request_id, () => mounted.current, (r) => setBusy(r));
      if (!mounted.current) return;
      if (r.status === 'error') setError(requestError(r));
      else if (r.result) setResult(r.result);
    } catch (err) {
      if (mounted.current) setError(errMsg(err));
    } finally {
      if (mounted.current) setBusy(undefined);
    }
  };

  return (
    <form className="scan-form" onSubmit={submit}>
      <h3>Discovery scan</h3>
      <p className="muted small">
        Reads a block of up to 125 registers and lists the non-zero ones that no catalog entry covers. Read-only
        (function 03/04); an address range the inverter does not support returns an error.
      </p>
      <div className="toolbar">
        <label>
          Function
          <select value={fc} onChange={(e) => setFc(Number(e.target.value))}>
            <option value={4}>04 input</option>
            <option value={3}>03 holding</option>
          </select>
        </label>
        <label>
          Start
          <input type="number" min={0} max={65535} value={start} onChange={(e) => setStart(Number(e.target.value))} />
        </label>
        <label>
          Count
          <input type="number" min={1} max={125} value={count} onChange={(e) => setCount(Number(e.target.value))} />
        </label>
        <button type="submit" disabled={!!busy}>
          {busy ? 'Scanning…' : 'Scan'}
        </button>
        {busy && <span className="muted small">{statusText(busy)}</span>}
        {error && <span className="error">{error}</span>}
      </div>
      {result && (
        <div>
          <p className="small muted">
            fc{result.fc} {result.start}..{result.start + result.count - 1}: {result.words.filter((w) => w !== 0).length}{' '}
            non-zero words, {result.uncatalogued.length} not in the catalog ({result.ms} ms)
            {result.simulated && ' · simulator mode: unknown addresses read 0'}
          </p>
          {result.uncatalogued.length > 0 && (
            <div className="table-scroll">
              <table className="catalog">
                <thead>
                  <tr>
                    <th>Address</th>
                    <th className="num">Value</th>
                    <th>Hex</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {result.uncatalogued.map((u) => (
                    <tr key={u.address}>
                      <td className="mono">{u.address}</td>
                      <td className="num mono">{u.value}</td>
                      <td className="mono">0x{hex(u.value)}</td>
                      <td className="actions">
                        <button type="button" onClick={() => onAddRegister({ fc: result.fc, address: u.address })}>
                          Add as register
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      )}
    </form>
  );
}
