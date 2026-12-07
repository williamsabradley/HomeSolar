// Unit 7 imports and registers every widget type here. Import this module once for side effects.
import { registerWidget } from './registry';
import PlaceholderWidget from './PlaceholderWidget';

registerWidget({ type: 'line', label: 'Line chart', defaultSize: { w: 6, h: 4 }, component: PlaceholderWidget });

export * from './registry';
