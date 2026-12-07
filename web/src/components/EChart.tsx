import { useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import * as echarts from 'echarts';
import { adaptOption, layoutPatch, NARROW_PX } from './chartAdapt';

export interface EChartProps {
  option: echarts.EChartsCoreOption;
  /** Called with the ECharts instance after init (e.g. to bind 'datazoom'). */
  onInit?: (chart: echarts.ECharts) => void;
  style?: CSSProperties;
  /** Replace instead of merge options on update. */
  notMerge?: boolean;
}

const isTouch = () => typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia('(pointer: coarse)').matches;

/** Thin ECharts wrapper: auto-resizes with its container, dark theme, phone- and touch-friendly. */
export default function EChart({ option, onInit, style, notMerge = true }: EChartProps) {
  const ref = useRef<HTMLDivElement>(null);
  const chart = useRef<echarts.ECharts | null>(null);
  const [narrow, setNarrow] = useState(false);
  const touch = useMemo(isTouch, []);
  /** The option last applied in full; when only the width class changes, layout is merged instead. */
  const applied = useRef<echarts.EChartsCoreOption | null>(null);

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
      applied.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const adapted = useMemo(() => adaptOption({ backgroundColor: 'transparent', ...option }, { narrow, touch }), [option, narrow, touch]);
  useEffect(() => {
    const c = chart.current;
    if (!c) return;
    if (applied.current === option) {
      // Same option, new width class (e.g. a rotated phone): keep the user's legend toggles and zoom.
      c.setOption(layoutPatch(adapted) as echarts.EChartsCoreOption, { notMerge: false });
    } else {
      c.setOption(adapted as echarts.EChartsCoreOption, { notMerge });
      applied.current = option;
    }
  }, [adapted, option, notMerge]);

  return <div ref={ref} style={{ width: '100%', height: '100%', minHeight: 120, ...style }} />;
}
