import { useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import * as echarts from 'echarts';
import { adaptOption, NARROW_PX } from './chartAdapt';

export interface EChartProps {
  option: echarts.EChartsCoreOption;
  /** Called with the ECharts instance after init (e.g. to bind 'datazoom'). */
  onInit?: (chart: echarts.ECharts) => void;
  style?: CSSProperties;
  /** Replace instead of merge options on update. */
  notMerge?: boolean;
}

/** Thin ECharts wrapper: auto-resizes with its container, dark theme, phone-friendly on narrow widths. */
export default function EChart({ option, onInit, style, notMerge = true }: EChartProps) {
  const ref = useRef<HTMLDivElement>(null);
  const chart = useRef<echarts.ECharts | null>(null);
  const [narrow, setNarrow] = useState(false);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const c = echarts.init(el, 'dark', { renderer: 'canvas' });
    chart.current = c;
    onInit?.(c);
    const fit = () => setNarrow(el.clientWidth > 0 && el.clientWidth < NARROW_PX);
    fit();
    const ro = new ResizeObserver(() => {
      c.resize();
      fit();
    });
    ro.observe(el);
    return () => {
      ro.disconnect();
      c.dispose();
      chart.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const adapted = useMemo(() => adaptOption({ backgroundColor: 'transparent', ...option }, narrow), [option, narrow]);
  useEffect(() => {
    chart.current?.setOption(adapted as echarts.EChartsCoreOption, { notMerge });
  }, [adapted, notMerge]);

  return <div ref={ref} style={{ width: '100%', height: '100%', minHeight: 120, ...style }} />;
}
