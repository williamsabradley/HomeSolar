// Small-screen and touch adjustments applied to every ECharts option by the EChart wrapper, so each
// chart doesn't need its own phone variant.

/** Container width (px) below which a chart counts as "narrow" (phones, portrait). */
export const NARROW_PX = 520;

/** How the chart is being shown: `narrow` from its container width, `touch` from a coarse pointer. */
export interface ChartEnv {
  narrow: boolean;
  touch: boolean;
}

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === 'object' && v !== null && !Array.isArray(v);

/** Applies `f` to a component that may be given as one object or an array of them. */
function each(v: unknown, f: (o: Obj) => Obj): unknown {
  if (Array.isArray(v)) return v.map((x) => (isObj(x) ? f(x) : x));
  return isObj(v) ? f(v) : v;
}

/**
 * Returns `option` adjusted for where the chart is shown:
 * - always: tooltips stay inside the chart (`confine`; ECharts shows them on tap too), the first
 *   and last labels of time/value x axes stay inside the chart, and y-axis names get room under a
 *   top legend;
 * - narrow: legends become one scrollable row with smaller text; the slider dataZoom is taller and
 *   easier to grab;
 * - touch: "inside" zoom no longer pans on a one-finger drag, so swiping over a chart scrolls the
 *   page (pinch and the slider still zoom and pan).
 */
export function adaptOption<T extends object>(option: T, env: ChartEnv): T {
  const o = option as Obj;
  const out: Obj = { ...o };
  if (o.tooltip !== undefined) out.tooltip = each(o.tooltip, (t) => ({ confine: true, ...t }));
  // Edge labels sit inside the plot instead of being clipped at the chart's edges. Category axes
  // keep centred labels under their bands.
  if (o.xAxis !== undefined) {
    out.xAxis = each(o.xAxis, (x) => {
      if (x.type !== 'time' && x.type !== 'value') return x;
      const label = isObj(x.axisLabel) ? x.axisLabel : {};
      return { ...x, axisLabel: { alignMinLabel: 'left', alignMaxLabel: 'right', ...label } };
    });
  }
  // A full-width legend row at the top collides with y-axis names (units) drawn above the plot:
  // give the plot a little more head room.
  const topLegend = (l: unknown) =>
    isObj(l) && l.show !== false && l.orient !== 'vertical' && l.bottom === undefined && (l.top === undefined || l.top === 0 || l.top === 'top');
  const legends = Array.isArray(o.legend) ? o.legend : [o.legend];
  const named = (Array.isArray(o.yAxis) ? o.yAxis : [o.yAxis]).some(
    (y) => isObj(y) && typeof y.name === 'string' && y.name !== '' && (y.nameLocation === undefined || y.nameLocation === 'end'),
  );
  if (named && legends.some(topLegend) && isObj(o.grid) && typeof o.grid.top === 'number') out.grid = { ...o.grid, top: o.grid.top + 14 };
  // Narrow category charts: a centred last label (e.g. "Mon 7 Dec") needs a margin to not be clipped.
  const category = (Array.isArray(o.xAxis) ? o.xAxis : [o.xAxis]).some((x) => isObj(x) && x.type === 'category');
  const g = out.grid;
  if (env.narrow && category && isObj(g) && typeof g.right === 'number' && g.right < 28) out.grid = { ...g, right: 28 };
  if (env.narrow && o.legend !== undefined) {
    out.legend = each(o.legend, (l) => {
      // Vertical legends (pies) keep their own layout.
      if (l.orient === 'vertical') return l;
      const ts = isObj(l.textStyle) ? l.textStyle : {};
      return { ...l, type: 'scroll', itemGap: 8, pageIconSize: 12, textStyle: { fontSize: 11, ...ts } };
    });
  }
  if ((env.narrow || env.touch) && o.dataZoom !== undefined) {
    out.dataZoom = each(o.dataZoom, (z) => {
      if (z.type === 'slider' && env.narrow) {
        const h = typeof z.height === 'number' ? z.height : 0;
        return { ...z, height: Math.max(h, 22), brushSelect: false, handleSize: '110%' };
      }
      if (z.type === 'inside' && env.touch) return { ...z, moveOnMouseMove: false, moveOnMouseWheel: false };
      return z;
    });
  }
  return out as T;
}

const omit = (o: Obj, keys: string[]): Obj => Object.fromEntries(Object.entries(o).filter(([k]) => !keys.includes(k)));

/**
 * The layout-only part of an adapted option (legend, dataZoom, grid), without legend selection or
 * zoom window, for merging into a live chart when only its width class changed: the user's hidden
 * series and zoom survive e.g. rotating the phone.
 */
export function layoutPatch(adapted: object): Obj {
  const o = adapted as Obj;
  const out: Obj = {};
  if (o.legend !== undefined) out.legend = each(o.legend, (l) => omit(l, ['selected', 'data']));
  if (o.dataZoom !== undefined) out.dataZoom = each(o.dataZoom, (z) => omit(z, ['start', 'end', 'startValue', 'endValue']));
  if (o.grid !== undefined) out.grid = o.grid;
  return out;
}
