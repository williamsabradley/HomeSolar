import { useMemo } from 'react';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';
import EChart from '../components/EChart';
import type { WidgetProps } from './registry';

/** Simple line chart used until unit 7 provides the real widget library. */
export default function PlaceholderWidget({ def, range }: WidgetProps) {
  const { data } = useAsync(() => api.series(def.tags, range.from, range.to), [def.tags.join(), range.from, range.to]);
  const option = useMemo(
    () => ({
      tooltip: { trigger: 'axis' },
      legend: {},
      xAxis: { type: 'time' },
      yAxis: { type: 'value' },
      series: (data?.series ?? []).map((s) => ({ name: s.name, type: 'line', showSymbol: false, data: s.points.map((p) => [p[0], p[1]]) })),
    }),
    [data],
  );
  return <EChart option={option} />;
}
