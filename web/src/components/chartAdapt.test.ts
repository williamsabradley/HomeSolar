import { adaptOption } from './chartAdapt';

describe('adaptOption', () => {
  const opt = {
    tooltip: { trigger: 'axis' },
    legend: { type: 'plain', top: 0, textStyle: { color: '#fff' } },
    dataZoom: [
      { type: 'inside', start: 0, end: 100 },
      { type: 'slider', height: 16 },
    ],
    series: [],
  };

  it('confines tooltips at any width and leaves the rest alone when wide', () => {
    const w = adaptOption(opt, false);
    expect(w.tooltip).toEqual({ trigger: 'axis', confine: true });
    expect(w.legend).toBe(opt.legend);
    expect(w.dataZoom).toBe(opt.dataZoom);
    // An explicit confine: false is kept.
    expect(adaptOption({ tooltip: [{ confine: false }] }, true).tooltip).toEqual([{ confine: false }]);
  });

  it('makes legends scroll and zoom touch-friendly when narrow', () => {
    const n = adaptOption(opt, true);
    expect(n.legend).toMatchObject({ type: 'scroll', top: 0, textStyle: { color: '#fff', fontSize: 11 } });
    expect(n.dataZoom[0]).toMatchObject({ type: 'inside', moveOnMouseMove: false, zoomOnMouseWheel: false });
    expect(n.dataZoom[1]).toMatchObject({ type: 'slider', height: 22, brushSelect: false });
    // Vertical legends and options without these components pass through.
    const v = { orient: 'vertical', right: 0 };
    expect(adaptOption({ legend: v }, true).legend).toBe(v);
    expect(adaptOption({ series: [] }, true)).toEqual({ series: [] });
  });

  it('keeps edge x labels inside and makes room for y-axis names under a top legend', () => {
    const o = { legend: { top: 0 }, grid: { top: 30, left: 8 }, xAxis: { type: 'time', axisLabel: { color: '#aaa' } }, yAxis: [{ name: 'kWh' }] };
    expect(adaptOption(o, false).xAxis).toEqual({ type: 'time', axisLabel: { alignMinLabel: 'left', alignMaxLabel: 'right', color: '#aaa' } });
    expect(adaptOption(o, false).grid).toEqual({ top: 44, left: 8 });
    expect(adaptOption(o, true).grid).toEqual({ top: 44, left: 8 });
    expect(adaptOption({ ...o, yAxis: { name: '%', nameLocation: 'middle' } }, true).grid).toBe(o.grid);
    // No axis name, or a legend at the bottom: grid untouched.
    expect(adaptOption({ ...o, yAxis: {} }, true).grid).toBe(o.grid);
    expect(adaptOption({ ...o, legend: { top: 'bottom' } }, true).grid).toBe(o.grid);
  });
});
