import { useEffect, useRef, type CSSProperties } from 'react';
import * as echarts from 'echarts';

export interface EChartProps {
  option: echarts.EChartsCoreOption;
  /** Called with the ECharts instance after init (e.g. to bind 'datazoom'). */
  onInit?: (chart: echarts.ECharts) => void;
  style?: CSSProperties;
  /** Replace instead of merge options on update. */
  notMerge?: boolean;
}

/** Thin ECharts wrapper: auto-resizes with its container, dark theme. */
export default function EChart({ option, onInit, style, notMerge = true }: EChartProps) {
  const ref = useRef<HTMLDivElement>(null);
  const chart = useRef<echarts.ECharts | null>(null);

  useEffect(() => {
    if (!ref.current) return;
    const c = echarts.init(ref.current, 'dark', { renderer: 'canvas' });
    chart.current = c;
    onInit?.(c);
    const ro = new ResizeObserver(() => c.resize());
    ro.observe(ref.current);
    return () => {
      ro.disconnect();
      c.dispose();
      chart.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    chart.current?.setOption({ backgroundColor: 'transparent', ...option } as echarts.EChartsCoreOption, { notMerge });
  }, [option, notMerge]);

  return <div ref={ref} style={{ width: '100%', height: '100%', minHeight: 120, ...style }} />;
}
