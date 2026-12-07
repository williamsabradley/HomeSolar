-- Unit 9: saved trends get a modification time (the table itself is in 0001_init.sql).
ALTER TABLE saved_trends ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT now();
