// "Which Synergy plan is cheapest for me?" (unit 15): the same measured history priced under each plan.
import { useMemo, useState } from 'react';
import EChart from '../components/EChart';
import { useAsync } from '../api/hooks';
import { axisStyle, tooltipBase } from '../widgets/lib/chart';
import { cssVar } from '../widgets/lib/palette';
import { costsApi, type CompareResponse, money } from './CostsApi';

const RANGES = [
  { label: 'Last 30 days', from: undefined },
  { label: 'Last 7 days', from: 'now-7d' },
  { label: 'Last 90 days', from: 'now-90d' },
  { label: 'Last 365 days', from: 'now-365d' },
];

export default function PlanCompare({ refreshKey = 0 }: { refreshKey?: number }) {
  const [ix, setIx] = useState(0);
  const { data, error, loading } = useAsync(() => costsApi.compare(RANGES[ix].from), [ix, refreshKey]);
  return (
    <div className="card">
      <h2>Which Synergy plan is cheapest for me?</h2>
      <div className="toolbar">
        {RANGES.map((r, i) => (
          <button key={r.label} className={i === ix ? 'primary' : undefined} onClick={() => setIx(i)}>
            {r.label}
          </button>
        ))}
        {loading && <span className="muted">Loading…</span>}
      </div>
      {error && <p className="error">{error}</p>}
      {data && <CompareBody c={data} />}
    </div>
  );
}

function CompareBody({ c }: { c: CompareResponse }) {
  const option = useMemo(() => {
    const plans = [...c.plans].reverse();
    return {
      grid: { left: 8, right: 70, top: 8, bottom: 24, containLabel: true },
      tooltip: { ...tooltipBase(), trigger: 'item', valueFormatter: (v: number) => `${money(v, 0)} / year` },
      xAxis: { type: 'value', ...axisStyle(), axisLabel: { ...axisStyle().axisLabel, formatter: (v: number) => `$${v}` } },
      yAxis: { type: 'category', data: plans.map((p) => (p.current ? `${p.name} (current)` : p.name)), ...axisStyle() },
      series: [
        {
          type: 'bar',
          name: 'Annualised net cost',
          barMaxWidth: 22,
          label: { show: true, position: 'right', color: cssVar('--text'), formatter: (p: { value: number }) => money(p.value, 0) },
          data: plans.map((p) => ({
            value: p.annual_net_cost ?? 0,
            itemStyle: {
              color: p.cheapest ? cssVar('--battery') : p.current ? cssVar('--grid') : cssVar('--muted'),
              borderRadius: [0, 4, 4, 0],
            },
          })),
        },
      ],
    };
  }, [c]);
  if (c.days_used === 0) return <p className="muted">No measured days in this range yet: the comparison needs at least one day of data.</p>;
  const cheapest = c.plans.find((p) => p.cheapest);
  const current = c.plans.find((p) => p.current);
  return (
    <>
      {c.low_confidence && (
        <p style={{ color: 'var(--warn)' }}>
          ⚠ Only {c.days_used} day{c.days_used === 1 ? '' : 's'} of data: treat this as a rough guide until there is at least a week (ideally a full year, since
          usage and solar change with the seasons).
        </p>
      )}
      {cheapest && current && (
        <p>
          {cheapest.current ? (
            <>Your current tariff is the cheapest of these plans for your measured usage.</>
          ) : (
            <>
              <strong>{cheapest.name}</strong> would have cost about <strong>{money(Math.abs(cheapest.annual_diff_vs_current ?? 0), 0)} a year less</strong>{' '}
              than your current tariff.
            </>
          )}
        </p>
      )}
      <EChart option={option} style={{ height: 40 + c.plans.length * 46 }} />
      <div style={{ overflowX: 'auto' }}>
        <table>
          <thead>
            <tr>
              <th>Plan</th>
              <th>Import</th>
              <th>Supply</th>
              <th>Export credit</th>
              <th>Net cost ({c.days_used} d)</th>
              <th>Saved vs no solar</th>
              <th>Per year</th>
              <th>vs current</th>
            </tr>
          </thead>
          <tbody>
            {c.plans.map((p) => (
              <tr key={p.id}>
                <td>
                  {p.name}
                  {p.current && <span className="muted"> (current)</span>}
                  {p.cheapest && <span style={{ color: 'var(--battery)' }}> ✓ cheapest</span>}
                  {p.requires_advanced_meter && <div className="muted" style={{ fontSize: '0.8rem' }}>Requires an advanced meter</div>}
                </td>
                <td>{money(p.import_cost)}</td>
                <td>{money(p.supply_cost)}</td>
                <td>{money(p.export_credit)}</td>
                <td>{money(p.net_cost)}</td>
                <td>{money(p.savings)}</td>
                <td>{money(p.annual_net_cost, 0)}</td>
                <td style={{ color: (p.annual_diff_vs_current ?? 0) < 0 ? 'var(--battery)' : undefined }}>
                  {p.current ? '–' : `${(p.annual_diff_vs_current ?? 0) > 0 ? '+' : ''}${money(p.annual_diff_vs_current, 0)}`}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="muted" style={{ fontSize: '0.8rem' }}>
        Every plan is priced on the same measured imports and exports, with DEBS buyback. Per-year figures scale the {c.days_used}-day result by 365/
        {c.days_used}. {c.note}.
      </p>
    </>
  );
}
