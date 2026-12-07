import { useState } from 'react';
import RegisterCatalog from './SettingsCatalog';
import { CollectorStatusCard, ConnectionForm } from './SettingsConnection';
import DeviceVerification, { type RegisterPrefill } from './SettingsVerify';

// Page-scoped styles (kept here rather than in the shared styles.css).
const CSS = `
.settings-page { display: flex; flex-direction: column; gap: 1rem; }
.settings-top { display: grid; grid-template-columns: minmax(0, 2fr) minmax(260px, 1fr); gap: 1rem; align-items: start; }
.settings-form { display: flex; flex-direction: column; gap: 0.75rem; }
.settings-fields { display: grid; grid-template-columns: repeat(auto-fill, minmax(160px, 1fr)); gap: 0.75rem; margin-bottom: 0.75rem; }
.settings-fields .wide { grid-column: 1 / -1; }
.settings-page label.check { flex-direction: row; align-items: center; gap: 0.4rem; }
.settings-page .small { font-size: 0.85rem; }
.settings-page .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 0.88rem; }
.settings-page .status-line { display: flex; align-items: center; gap: 0.5rem; margin-bottom: 0.75rem; font-size: 1.05rem; }
.settings-page .dot { width: 10px; height: 10px; border-radius: 50%; display: inline-block; }
.settings-page table.kv th { width: 40%; }
.settings-page .table-scroll { overflow-x: auto; }
.settings-page table.catalog td, .settings-page table.catalog th { padding: 0.35rem 0.5rem; white-space: nowrap; }
.settings-page table.catalog .num { text-align: right; }
.settings-page table.catalog input:not([type=checkbox]), .settings-page table.catalog select { padding: 0.25rem 0.4rem; width: 100%; min-width: 8rem; }
.settings-page table.catalog input.narrow { min-width: 4.5rem; width: 5.5rem; }
.settings-page table.catalog .actions { display: flex; gap: 0.35rem; align-items: center; }
.settings-page table.catalog .actions button { padding: 0.2rem 0.55rem; font-size: 0.85rem; }
.settings-page .group-row td { background: var(--panel-2); font-weight: 600; text-transform: uppercase; letter-spacing: 0.04em; font-size: 0.8rem; }
.settings-page .disabled-row td { color: var(--muted); }
.settings-page .detail-row td { white-space: normal; border-bottom: 1px dashed var(--border); }
.settings-page .badge { display: inline-block; padding: 0.05rem 0.45rem; border-radius: 999px; font-size: 0.75rem; border: 1px solid var(--border); color: var(--muted); }
.settings-page .badge.ok { color: var(--battery); border-color: var(--battery); }
.settings-page .badge.edited { color: var(--accent); border-color: var(--accent); }
.settings-page .badge.test-ok { color: var(--battery); border-color: var(--battery); }
.settings-page .badge.test-fail { color: var(--danger); border-color: var(--danger); }
.settings-page .badge.test-warn { color: var(--warn); border-color: var(--warn); }
.settings-page .verify-result { white-space: normal; min-width: 14rem; }
.settings-page .verify-result .error, .settings-page .verify-result .warn-text { display: block; }
.settings-page .warn-text { color: var(--warn); }
.settings-page .scan-form { margin-top: 1rem; border-top: 1px solid var(--border); padding-top: 0.75rem; }
.settings-page .scan-form .toolbar label { display: flex; flex-direction: column; gap: 0.2rem; }
.settings-page .scan-form input { width: 7rem; }
@media (max-width: 1000px) { .settings-top { grid-template-columns: 1fr; } }
`;

export default function SettingsPage() {
  const [prefill, setPrefill] = useState<RegisterPrefill | undefined>();
  const [verifyStamp, setVerifyStamp] = useState(0);
  return (
    <div className="page settings-page">
      <style>{CSS}</style>
      <h1>Settings</h1>
      <div className="settings-top">
        <ConnectionForm />
        <CollectorStatusCard />
      </div>
      <DeviceVerification
        onAddRegister={(p) => setPrefill({ ...p, nonce: Date.now() })}
        onVerified={() => setVerifyStamp((n) => n + 1)}
      />
      <RegisterCatalog verifyStamp={verifyStamp} prefill={prefill} />
    </div>
  );
}
