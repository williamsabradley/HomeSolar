import { useMemo } from 'react';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { useLatest, useSeries, useTagMeta } from './lib/data';
import { seriesStats } from './lib/energy';
import { formatAge, formatValue } from './lib/format';
import { optNum, optRecord, optStr } from './lib/options';
import { seriesColors } from './lib/palette';
import { isLive, resolveRange } from './lib/range';
import { Editor, NumberOpt, RangeOpt, SelectOpt } from './lib/editors';
import { NeedTags, WidgetState } from './lib/ui';

/** Latest values (name, value, unit, age) or min/avg/max over the range for the chosen tags. */
export default function TableWidget({ def, range }: WidgetProps) {
  const o = def.options;
  const mode = optStr(o, 'mode', 'latest');
  const decimals = optNum(o, 'decimals');
  const eff = resolveRange(range, o.range);
  const latest = useLatest();
  const meta = useTagMeta(def.tags);
  const res = useSeries(def.tags, eff, 500, { enabled: mode === 'stats', refreshMs: isLive(eff) ? 60_000 : undefined });
  const colors = seriesColors(def.tags, optRecord(o, 'colors'));

  const stats = useMemo(() => new Map((res.data?.series ?? []).map((s) => [s.key, { unit: s.unit, name: s.name, st: seriesStats(s.points) }])), [res.data]);

  if (def.tags.length === 0) return <NeedTags />;
  const name = (k: string) => latest.data?.get(k)?.name ?? meta?.get(k)?.name ?? k;
  const sw = (k: string) => <span className="hs-swatch" style={{ background: colors[k] }} />;

  if (mode === 'stats') {
    return (
      <div className="hs-widget">
        <div className="hs-table">
          <table>
            <thead>
              <tr>
                <th>Tag</th>
                <th className="num">Min</th>
                <th className="num">Avg</th>
                <th className="num">Max</th>
              </tr>
            </thead>
            <tbody>
              {def.tags.map((k) => {
                const s = stats.get(k);
                const u = s?.unit ?? meta?.get(k)?.unit ?? '';
                return (
                  <tr key={k}>
                    <td>
                      {sw(k)}
                      {s?.name ?? name(k)}
                    </td>
                    <td className="num">{formatValue(s?.st?.min, u, decimals)}</td>
                    <td className="num">{formatValue(s?.st?.avg, u, decimals)}</td>
                    <td className="num">{formatValue(s?.st?.max, u, decimals)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        <WidgetState loading={res.loading} error={res.error} empty={!res.data} />
      </div>
    );
  }

  return (
    <div className="hs-widget">
      <div className="hs-table">
        <table>
          <thead>
            <tr>
              <th>Tag</th>
              <th className="num">Value</th>
              <th className="num">Age</th>
            </tr>
          </thead>
          <tbody>
            {def.tags.map((k) => {
              const r = latest.data?.get(k);
              return (
                <tr key={k}>
                  <td>
                    {sw(k)}
                    {name(k)}
                  </td>
                  <td className="num">{r ? formatValue(r.value, r.unit, decimals) : '–'}</td>
                  <td className="num muted">{r ? formatAge(r.ts) : '–'}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <WidgetState loading={latest.loading} error={latest.data ? undefined : latest.error} empty={!latest.data} />
    </div>
  );
}

export function TableEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <SelectOpt {...p} k="mode" label="Columns" dflt="latest" choices={[['latest', 'Latest value + age'], ['stats', 'Min / avg / max over range']]} />
      <RangeOpt {...p} />
      <NumberOpt {...p} k="decimals" label="Decimals" min={0} max={6} step={1} />
    </Editor>
  );
}
