// Shared ECharts option fragments for the dark theme.
import { cssVar } from './palette';
import { formatTime, formatValue } from './format';

export function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c] as string);
}

export function axisStyle() {
  const border = cssVar('--border');
  return {
    axisLine: { lineStyle: { color: border } },
    axisTick: { lineStyle: { color: border } },
    splitLine: { lineStyle: { color: border, opacity: 0.5 } },
    axisLabel: { color: cssVar('--muted'), hideOverlap: true },
    nameTextStyle: { color: cssVar('--muted') },
  };
}

export function tooltipBase() {
  return {
    backgroundColor: cssVar('--panel-2'),
    borderColor: cssVar('--border'),
    textStyle: { color: cssVar('--text'), fontSize: 12 },
    confine: true,
  };
}

export function legendBase() {
  return { type: 'scroll' as const, top: 0, left: 0, right: 90, textStyle: { color: cssVar('--muted') }, icon: 'roundRect', itemWidth: 12, itemHeight: 8 };
}

interface AxisTooltipItem {
  seriesName?: string;
  seriesId?: string;
  marker?: string;
  value?: unknown;
  axisValue?: unknown;
}

/**
 * Axis tooltip formatter for time series: hides helper series (id starting with '__'), formats each
 * value with its unit (auto-scaled).
 */
export function timeTooltip(units: Record<string, string>, bucketS: () => number, decimals?: number) {
  return (raw: unknown): string => {
    const items = (Array.isArray(raw) ? raw : [raw]) as AxisTooltipItem[];
    const shown = items.filter((p) => !String(p.seriesId ?? '').startsWith('__'));
    if (shown.length === 0) return '';
    const ts = Number(shown[0].axisValue ?? (Array.isArray(shown[0].value) ? shown[0].value[0] : 0));
    const lines = shown.map((p) => {
      const v = Array.isArray(p.value) ? Number(p.value[1]) : Number(p.value);
      const name = p.seriesName ?? '';
      return `${p.marker ?? ''}${escapeHtml(name)}: <b>${escapeHtml(formatValue(v, units[p.seriesId ?? ''] ?? '', decimals))}</b>`;
    });
    return `${escapeHtml(formatTime(ts, bucketS()))}<br/>${lines.join('<br/>')}`;
  };
}
