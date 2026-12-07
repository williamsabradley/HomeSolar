-- Unit 9: saved trends get a modification time (the table itself is in 0001_init.sql).
ALTER TABLE saved_trends ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();
-- Trend names are unique ignoring case (the API also checks first, for a friendly error).
CREATE UNIQUE INDEX IF NOT EXISTS saved_trends_name_lower ON saved_trends (lower(name));
