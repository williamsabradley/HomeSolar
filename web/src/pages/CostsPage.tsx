// /costs (unit 15): projected and measured electricity costs, plan comparison and tariff settings.
import { useState } from 'react';
import CostsPanel from './CostsPanel';
import PlanCompare from './CostsCompare';
import TariffCard from './CostsTariff';

export default function CostsPage() {
  const [tab, setTab] = useState<'forecast' | 'history'>('forecast');
  // Remount the panels after the tariff is saved so they re-price.
  const [version, setVersion] = useState(0);
  return (
    <div className="page">
      <h1>Electricity costs &amp; savings</h1>
      <div className="toolbar">
        <button className={tab === 'forecast' ? 'primary' : undefined} onClick={() => setTab('forecast')}>
          Forecast
        </button>
        <button className={tab === 'history' ? 'primary' : undefined} onClick={() => setTab('history')}>
          History
        </button>
      </div>
      <CostsPanel key={`${tab}-${version}`} mode={tab} />
      <div style={{ marginBottom: '1rem' }}>
        <PlanCompare refreshKey={version} />
      </div>
      <TariffCard onSaved={() => setVersion((v) => v + 1)} />
    </div>
  );
}
