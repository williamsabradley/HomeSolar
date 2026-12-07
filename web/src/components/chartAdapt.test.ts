import { adaptOption, layoutPatch } from './chartAdapt';

const WIDE = { narrow: false, touch: false };
const PHONE = { narrow: true, touch: true };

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
    const w = adaptOption(opt, WIDE);
    expect(w.tooltip).toEqual({ trigger: 'axis', confine: true });
    expect(w.legend).toBe(opt.legend);
    expect(w.dataZoom).toBe(opt.dataZoom);
    // An explicit confine: false is kept.
    expect(adaptOption({ tooltip: [{ confine: false }] }, PHONE).tooltip).toEqual([{ confine: false }]);
  });

  it('makes legends scroll and zoom touch-friendly on phones', () => {
    const n = adaptOption(opt, PHONE);
    expect(n.legend).toMatchObject({ type: 'scroll', top: 0, textStyle: { color: '#fff', fontSize: 11 } });
    expect(n.dataZoom[0]).toMatchObject({ type: 'inside', moveOnMouseMove: false });
    expect(n.dataZoom[1]).toMatchObject({ type: 'slider', height: 22, brushSelect: false });
    // Vertical legends and options without these components pass through.
    const v = { orient: 'vertical', right: 0 };
    expect(adaptOption({ legend: v }, PHONE).legend).toBe(v);
    expect(adaptOption({ series: [] }, PHONE)).toEqual({ series: [] });
  });

  it('keeps mouse zoom on narrow desktop charts and touch panning off on wide touch screens', () => {
    const desk = adaptOption(opt, { narrow: true, touch: false });
    expect(desk.dataZoom[0]).toBe(opt.dataZoom[0]);
    expect(desk.dataZoom[1]).toMatchObject({ height: 22 });
    const tablet = adaptOption(opt, { narrow: false, touch: true });
    expect(tablet.dataZoom[0]).toMatchObject({ moveOnMouseMove: false });
    expect(tablet.dataZoom[1]).toBe(opt.dataZoom[1]);
  });

  it('keeps edge x labels inside and makes room for y-axis names under a top legend', () => {
    const o = { legend: { top: 0 }, grid: { top: 30, left: 8 }, xAxis: { type: 'time', axisLabel: { color: '#aaa' } }, yAxis: [{ name: 'kWh' }] };
    expect(adaptOption(o, WIDE).xAxis).toEqual({ type: 'time', axisLabel: { alignMinLabel: 'left', alignMaxLabel: 'right', color: '#aaa' } });
    const cat = { type: 'category', data: ['a'] };
    expect(adaptOption({ xAxis: cat }, WIDE).xAxis).toBe(cat);
    // Narrow category charts get a right margin for the centred last label.
    expect(adaptOption({ xAxis: cat, grid: { right: 16 } }, PHONE).grid).toEqual({ right: 28 });
    expect(adaptOption({ xAxis: cat, grid: { right: 16 } }, WIDE).grid).toEqual({ right: 16 });
    expect(adaptOption(o, WIDE).grid).toEqual({ top: 44, left: 8 });
    expect(adaptOption(o, PHONE).grid).toEqual({ top: 44, left: 8 });
    // Axis name not on top, no axis name, or no legend at the top: grid untouched.
    expect(adaptOption({ ...o, yAxis: { name: '%', nameLocation: 'middle' } }, PHONE).grid).toBe(o.grid);
    expect(adaptOption({ ...o, yAxis: {} }, PHONE).grid).toBe(o.grid);
    expect(adaptOption({ ...o, legend: { top: 'bottom' } }, PHONE).grid).toBe(o.grid);
    expect(adaptOption({ ...o, legend: { bottom: 0 } }, PHONE).grid).toBe(o.grid);
    expect(adaptOption({ ...o, legend: { show: false } }, PHONE).grid).toBe(o.grid);
  });
});

describe('layoutPatch', () => {
  it('keeps layout but drops legend selection and zoom window', () => {
    const p = layoutPatch({
      series: [{ type: 'line' }],
      legend: { type: 'scroll', selected: { a: false }, data: ['a'] },
      dataZoom: [{ type: 'slider', start: 10, end: 20, height: 22 }],
      grid: { top: 44 },
    });
    expect(p).toEqual({ legend: { type: 'scroll' }, dataZoom: [{ type: 'slider', height: 22 }], grid: { top: 44 } });
  });
});
