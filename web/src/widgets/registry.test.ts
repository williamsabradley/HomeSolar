import { describe, expect, it } from 'vitest';
import { getWidget, listWidgets } from './index';

describe('widget registry', () => {
  it('registers every widget type with an options editor', () => {
    const types = listWidgets().map((w) => w.type);
    expect(types).toEqual(['line', 'bar', 'gauge', 'stat', 'pie', 'heatmap', 'scatter', 'table', 'sankey', 'text']);
    for (const w of listWidgets()) {
      expect(w.label).toBeTruthy();
      expect(w.description).toBeTruthy();
      expect(w.optionsEditor).toBeDefined();
      expect(w.defaultSize.w).toBeGreaterThan(0);
    }
    expect(getWidget('gauge')?.maxTags).toBe(1);
    expect(getWidget('scatter')?.maxTags).toBe(2);
    expect(getWidget('text')?.maxTags).toBe(0);
    expect(getWidget('nope')).toBeUndefined();
  });
});
