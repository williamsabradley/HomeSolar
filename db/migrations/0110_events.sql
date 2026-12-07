-- Unit 10: events, inverter faults & alerts. Extends the core `events` table additively.
--   kind     specific event type (status_change, fault, derating, collector_disconnected,
--            stale_data, over_temperature, grid_voltage, grid_frequency, pv_voltage, rule,
--            daily_summary); `source` keeps the coarse category.
--   tag      tag key the event is about (if any); value = the triggering reading.
--   cond     detector condition key while the event represents an ongoing condition
--            (e.g. 'fault', 'grid_voltage:l1_voltage', 'rule:r1'); NULL for one-off events.
ALTER TABLE events ADD COLUMN IF NOT EXISTS kind TEXT;
UPDATE events SET kind = source WHERE kind IS NULL;
ALTER TABLE events ALTER COLUMN kind SET DEFAULT 'system';
ALTER TABLE events ALTER COLUMN kind SET NOT NULL;
ALTER TABLE events ADD COLUMN IF NOT EXISTS tag TEXT;
ALTER TABLE events ADD COLUMN IF NOT EXISTS value DOUBLE PRECISION;
ALTER TABLE events ADD COLUMN IF NOT EXISTS cond TEXT;
ALTER TABLE events ADD COLUMN IF NOT EXISTS acknowledged_at TIMESTAMPTZ;
ALTER TABLE events ADD COLUMN IF NOT EXISTS acknowledged_by TEXT;

-- At most one active (uncleared) event per condition.
CREATE UNIQUE INDEX IF NOT EXISTS events_active_cond ON events (cond)
    WHERE cleared_at IS NULL AND cond IS NOT NULL;
CREATE INDEX IF NOT EXISTS events_active ON events (ts DESC) WHERE cleared_at IS NULL;
CREATE INDEX IF NOT EXISTS events_kind_ts ON events (kind, ts DESC);
