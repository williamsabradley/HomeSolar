// Number / unit formatting with automatic SI scaling for power and energy units.

interface Scale {
  factor: number;
  unit: string;
}

// Units that get k/M prefixes when large. Ordered ladders: base unit first.
const LADDERS: Record<string, string[]> = {
  W: ['W', 'kW', 'MW', 'GW'],
  VA: ['VA', 'kVA', 'MVA'],
  var: ['var', 'kvar', 'Mvar'],
  Wh: ['Wh', 'kWh', 'MWh', 'GWh'],
  kW: ['kW', 'MW', 'GW'],
  kWh: ['kWh', 'MWh', 'GWh'],
};

/** Pick a display scale for |value| in `unit`: W→kW at ≥1000, kWh→MWh at ≥1000 and so on. */
export function scaleFor(value: number, unit: string): Scale {
  const ladder = LADDERS[unit];
  if (!ladder || !Number.isFinite(value)) return { factor: 1, unit };
  let i = 0;
  let abs = Math.abs(value);
  while (abs >= 1000 && i < ladder.length - 1) {
    abs /= 1000;
    i++;
  }
  return { factor: Math.pow(1000, i), unit: ladder[i] };
}

/** Default decimals for a scaled magnitude. */
function autoDecimals(abs: number): number {
  if (abs === 0) return 0;
  if (abs >= 100) return 0;
  if (abs >= 10) return 1;
  return 2;
}

/** Scale and round a value; returns the numeric text and the display unit separately. */
export function scaleValue(value: number | null | undefined, unit = '', decimals?: number): { text: string; unit: string } {
  if (value === null || value === undefined || !Number.isFinite(value)) return { text: '–', unit };
  const s = scaleFor(value, unit);
  const v = value / s.factor;
  const d = decimals ?? autoDecimals(Math.abs(v));
  return { text: v.toFixed(d), unit: s.unit };
}

/** Format a value with its (auto-scaled) unit, e.g. 2534 W → "2.53 kW". */
export function formatValue(value: number | null | undefined, unit = '', decimals?: number): string {
  const { text, unit: u } = scaleValue(value, unit, decimals);
  if (!u) return text;
  return u === '%' || u.startsWith('°') ? `${text}${u}` : `${text} ${u}`;
}

/** Format an energy amount in kWh (auto-scaled to MWh, or Wh when small). */
export function formatKWh(kwh: number | null | undefined, decimals?: number): string {
  if (kwh !== null && kwh !== undefined && Number.isFinite(kwh) && kwh !== 0 && Math.abs(kwh) < 1) {
    return formatValue(kwh * 1000, 'Wh', decimals ?? 0);
  }
  return formatValue(kwh, 'kWh', decimals);
}

/** Human bucket width: 60 → "60s", 900 → "15m", 3600 → "1h", 86400 → "1d". */
export function formatBucket(seconds: number): string {
  if (!seconds) return 'raw';
  if (seconds < 120) return `${seconds}s`;
  if (seconds < 3600) return `${Math.round(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.round(seconds / 3600)}h`;
  return `${Math.round(seconds / 86400)}d`;
}

/** Age of a timestamp relative to now: "4s", "3m", "2h", "5d". */
export function formatAge(ts: string | number, now: number = Date.now()): string {
  const t = typeof ts === 'number' ? ts : Date.parse(ts);
  if (Number.isNaN(t)) return '–';
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

/** Short local time label for an epoch-ms timestamp, granularity depending on the bucket. */
export function formatTime(ms: number, bucketS = 0): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  const date = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  if (bucketS >= 86400) return date;
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  return bucketS > 0 && bucketS < 60 ? `${date} ${time}:${pad(d.getSeconds())}` : `${date} ${time}`;
}
