// Unit 7: the chart widget library. Import this module once for side effects (registers every widget type);
// it also re-exports the registry API, WidgetFrame and the shared helpers.
import './widgets.css';
import { registerWidget } from './registry';
import LineWidget, { LineEditor } from './LineWidget';
import BarWidget, { BarEditor } from './BarWidget';
import GaugeWidget, { GaugeEditor } from './GaugeWidget';
import StatWidget, { StatEditor } from './StatWidget';
import PieWidget, { PieEditor } from './PieWidget';
import HeatmapWidget, { HeatmapEditor } from './HeatmapWidget';
import ScatterWidget, { ScatterEditor } from './ScatterWidget';
import TableWidget, { TableEditor } from './TableWidget';
import SankeyWidget, { SankeyEditor } from './SankeyWidget';
import TextWidget, { TextEditor } from './TextWidget';

registerWidget({
  type: 'line',
  label: 'Line chart',
  description: 'Multi-series time chart: line/area/step, stacking, min/max band, dual axis by unit, thresholds; zooming in fetches finer data.',
  defaultSize: { w: 6, h: 4 },
  component: LineWidget,
  optionsEditor: LineEditor,
});
registerWidget({
  type: 'bar',
  label: 'Bar chart',
  description: 'Bars per hour/day/week/month; energy counters show the energy per period, other tags the average.',
  defaultSize: { w: 6, h: 4 },
  component: BarWidget,
  optionsEditor: BarEditor,
});
registerWidget({
  type: 'gauge',
  label: 'Gauge',
  description: 'Latest value of one tag on a dial with colored bands.',
  defaultSize: { w: 3, h: 4 },
  maxTags: 1,
  component: GaugeWidget,
  optionsEditor: GaugeEditor,
});
registerWidget({
  type: 'stat',
  label: 'Stat',
  description: 'Big number with sparkline and optional change vs the previous period.',
  defaultSize: { w: 3, h: 3 },
  maxTags: 1,
  component: StatWidget,
  optionsEditor: StatEditor,
});
registerWidget({
  type: 'pie',
  label: 'Pie / donut',
  description: 'Share of several tags: latest values or energy over the range.',
  defaultSize: { w: 4, h: 4 },
  component: PieWidget,
  optionsEditor: PieEditor,
});
registerWidget({
  type: 'heatmap',
  label: 'Heatmap',
  description: 'Hour-of-day × day grid or calendar of daily values for one tag.',
  defaultSize: { w: 6, h: 5 },
  maxTags: 1,
  component: HeatmapWidget,
  optionsEditor: HeatmapEditor,
});
registerWidget({
  type: 'scatter',
  label: 'Scatter',
  description: 'X vs Y of two tags over the range (first tag = X).',
  defaultSize: { w: 4, h: 4 },
  maxTags: 2,
  component: ScatterWidget,
  optionsEditor: ScatterEditor,
});
registerWidget({
  type: 'table',
  label: 'Table',
  description: 'Latest values with age, or min/avg/max over the range.',
  defaultSize: { w: 4, h: 4 },
  component: TableWidget,
  optionsEditor: TableEditor,
});
registerWidget({
  type: 'sankey',
  label: 'Energy flow',
  description: 'Live power flow from solar, grid and battery to home, export and battery charge.',
  defaultSize: { w: 6, h: 4 },
  maxTags: 6,
  component: SankeyWidget,
  optionsEditor: SankeyEditor,
});
registerWidget({
  type: 'text',
  label: 'Text / heading',
  description: 'Static note or heading (markdown-ish), no tags.',
  defaultSize: { w: 4, h: 2 },
  maxTags: 0,
  component: TextWidget,
  optionsEditor: TextEditor,
});

export * from './registry';
export { default as WidgetFrame } from './WidgetFrame';
export type { WidgetFrameProps } from './WidgetFrame';
export { resolveRange, rangeToMs, toMs } from './lib/range';
export { useSeries, useLatest, useTagMeta } from './lib/data';
export { formatValue, formatKWh, scaleValue } from './lib/format';
export { colorForKey, seriesColors } from './lib/palette';
