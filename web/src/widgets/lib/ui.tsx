import type { ReactNode } from 'react';

/**
 * Loading / error / empty overlay. Renders nothing when there is content to show.
 * Loading is only shown when there is no data yet (refreshes keep the old chart visible).
 */
export function WidgetState({ loading, error, empty, emptyText = 'No data' }: { loading?: boolean; error?: string; empty?: boolean; emptyText?: ReactNode }) {
  if (error) return <div className="hs-state error">⚠ {error}</div>;
  if (loading && empty) return <div className="hs-state loading">Loading…</div>;
  if (empty) return <div className="hs-state">{emptyText}</div>;
  return null;
}

/** Hint shown when a widget needs tags. */
export function NeedTags({ n = 1 }: { n?: number }) {
  return <div className="hs-state">{n === 1 ? 'Select a tag' : `Select ${n} tags`}</div>;
}
