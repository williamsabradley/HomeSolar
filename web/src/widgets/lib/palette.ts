// Dark-theme colors. Domain colors come from the CSS variables in styles.css
// (--solar, --battery, --grid, --load); other tags get a stable color from a fallback palette.

const FALLBACKS: Record<string, string> = {
  '--solar': '#f5b301',
  '--battery': '#3fb950',
  '--grid': '#58a6ff',
  '--load': '#d2a8ff',
  '--danger': '#f85149',
  '--warn': '#d29922',
  '--text': '#e6edf3',
  '--muted': '#8b98a5',
  '--border': '#2a3542',
  '--panel': '#171e26',
  '--panel-2': '#1f2832',
};

/** Read a CSS custom property from :root, falling back to the built-in value. */
export function cssVar(name: string): string {
  if (typeof document !== 'undefined') {
    const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    if (v) return v;
  }
  return FALLBACKS[name] ?? '#888888';
}

/** Generic series palette for tags outside the solar/battery/grid/load families. */
export const PALETTE = ['#39c5cf', '#ff7b72', '#ffa657', '#7ee787', '#a5d6ff', '#f778ba', '#e3b341', '#56d4dd', '#bc8cff', '#ffab70'];

/** The domain family of a tag key, if any. */
export function tagFamily(key: string): 'solar' | 'battery' | 'grid' | 'load' | undefined {
  const k = key.toLowerCase();
  if (/^(pv|solar|gen_|ac_power)/.test(k) || k === 'gen') return 'solar';
  if (/^(battery|bat_|charge|discharge|soc)/.test(k)) return 'battery';
  if (/^(grid|import|export|l[123]_)/.test(k)) return 'grid';
  if (/^(load|house|consumption|home)/.test(k)) return 'load';
  return undefined;
}

function hash(s: string): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  return Math.abs(h);
}

/**
 * Default color for a tag key: family color from CSS vars (solar=pv*, battery*, grid*, load*);
 * a second tag of the same family within one chart gets a palette color instead (pass `used`).
 */
export function colorForKey(key: string, used?: Set<string>): string {
  const fam = tagFamily(key);
  if (fam) {
    const c = cssVar(`--${fam}`);
    if (!used || !used.has(c)) {
      used?.add(c);
      return c;
    }
  }
  let i = hash(key) % PALETTE.length;
  if (used) {
    for (let n = 0; n < PALETTE.length && used.has(PALETTE[i]); n++) i = (i + 1) % PALETTE.length;
    used.add(PALETTE[i]);
  }
  return PALETTE[i];
}

/** Colors for an ordered list of keys, honouring explicit overrides (options.colors). */
export function seriesColors(keys: string[], overrides?: Record<string, string>): Record<string, string> {
  const used = new Set<string>();
  const out: Record<string, string> = {};
  for (const k of keys) if (overrides?.[k]) used.add(overrides[k]);
  for (const k of keys) out[k] = overrides?.[k] || colorForKey(k, used);
  return out;
}

/** Common ECharts styling for the dark theme. */
export function baseChartStyle() {
  const muted = cssVar('--muted');
  const border = cssVar('--border');
  return {
    textStyle: { color: cssVar('--text') },
    axisLine: { lineStyle: { color: border } },
    splitLine: { lineStyle: { color: border, opacity: 0.6 } },
    axisLabel: { color: muted },
    tooltipBg: cssVar('--panel-2'),
    border,
    muted,
  };
}
