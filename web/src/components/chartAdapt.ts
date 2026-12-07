// Small-screen adjustments applied to every ECharts option by the EChart wrapper, so each chart
// doesn't need its own phone variant.

/** Container width (px) below which a chart counts as "narrow" (phones, portrait). */
export const NARROW_PX = 520;

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === 'object' && v !== null && !Array.isArray(v);

/** Applies `f` to a component that may be given as one object or an array of them. */
function each(v: unknown, f: (o: Obj) => Obj): unknown {
  if (Array.isArray(v)) return v.map((x) => (isObj(x) ? f(x) : x));
  return isObj(v) ? f(v) : v;
}

/**
 * Returns `option` adjusted for the chart's width:
 * - always: tooltips stay inside the chart (`confine`; ECharts shows them on tap too), the first
 *   and last x labels are kept inside the chart, and y-axis names get room under a top legend;
 * - narrow: legends become one scrollable row with smaller text; the slider dataZoom is taller and
 *   easier to grab; "inside" zoom no longer pans on a one-finger drag, so swiping over a chart
 *   scrolls the page (the slider still zooms and pans).
 */
export function adaptOption<T extends object>(option: T, narrow: boolean): T {
  const o = option as Obj;
  const out: Obj = { ...o };
  if (o.tooltip !== undefined) out.tooltip = each(o.tooltip, (t) => ({ confine: true, ...t }));
  // The first/last x labels sit inside the plot instead of being clipped at the chart's edges.
  if (o.xAxis !== undefined) {
    out.xAxis = each(o.xAxis, (x) => {
      const label = isObj(x.axisLabel) ? x.axisLabel : {};
      return { ...x, axisLabel: { alignMinLabel: 'left', alignMaxLabel: 'right', ...label } };
    });
  }
  // A full-width legend row at the top collides with y-axis names (units) drawn above the plot:
  // give the plot a little more head room.
  const topLegend = (l: unknown) => isObj(l) && l.orient !== 'vertical' && (l.top === undefined || l.top === 0 || l.top === 'top');
  const legends = Array.isArray(o.legend) ? o.legend : [o.legend];
  const named = (Array.isArray(o.yAxis) ? o.yAxis : [o.yAxis]).some(
    (y) => isObj(y) && typeof y.name === 'string' && y.name !== '' && (y.nameLocation === undefined || y.nameLocation === 'end'),
  );
  if (named && legends.some(topLegend) && isObj(o.grid) && typeof o.grid.top === 'number') out.grid = { ...o.grid, top: o.grid.top + 14 };
  if (!narrow) return out as T;
  if (o.legend !== undefined) {
    out.legend = each(o.legend, (l) => {
      // Vertical legends (pies) keep their own layout.
      if (l.orient === 'vertical') return l;
      const ts = isObj(l.textStyle) ? l.textStyle : {};
      return { ...l, type: 'scroll', itemGap: 8, pageIconSize: 12, textStyle: { fontSize: 11, ...ts } };
    });
  }
  if (o.dataZoom !== undefined) {
    out.dataZoom = each(o.dataZoom, (z) => {
      if (z.type === 'slider') {
        const h = typeof z.height === 'number' ? z.height : 0;
        return { ...z, height: Math.max(h, 22), brushSelect: false, handleSize: '110%' };
      }
      if (z.type === 'inside') return { ...z, moveOnMouseMove: false, moveOnMouseWheel: false, zoomOnMouseWheel: false };
      return z;
    });
  }
  return out as T;
}
