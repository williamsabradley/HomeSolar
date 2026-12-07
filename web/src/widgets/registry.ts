// Widget registry: unit 7 registers chart widgets here; dashboards (unit 6), live view (unit 8)
// and trends (unit 9) render them through getWidget(type).
import type { ComponentType } from 'react';
import type { TimeRange, WidgetDef } from '../api/types';

export interface WidgetProps {
  def: WidgetDef;
  /** Dashboard-level time range; a widget may override via def.options.range. */
  range: TimeRange;
  /** Pixel size of the grid cell, for charts that need explicit sizing. */
  width?: number;
  height?: number;
}

export interface WidgetEditorProps {
  def: WidgetDef;
  onChange: (def: WidgetDef) => void;
}

export interface WidgetType {
  type: string;
  label: string;
  description?: string;
  /** Default grid size. */
  defaultSize: { w: number; h: number };
  /** Max number of tags (undefined = unlimited). */
  maxTags?: number;
  component: ComponentType<WidgetProps>;
  /** Optional editor for widget-specific options. */
  optionsEditor?: ComponentType<WidgetEditorProps>;
}

const registry = new Map<string, WidgetType>();

export function registerWidget(w: WidgetType): void {
  registry.set(w.type, w);
}

export function getWidget(type: string): WidgetType | undefined {
  return registry.get(type);
}

export function listWidgets(): WidgetType[] {
  return [...registry.values()];
}
