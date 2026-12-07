-- Unit 12: register verification through the collector.
--
-- The inverter's Modbus TCP gateway accepts a single client, which the collector holds. Any
-- on-demand device read (verify all registers, discovery scan, test read) is therefore queued
-- here by the server and executed by the collector between polls over its own connection.
CREATE TABLE device_requests (
    id          BIGSERIAL PRIMARY KEY,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    kind        TEXT NOT NULL CHECK (kind IN ('verify', 'scan', 'read')),
    params      JSONB NOT NULL DEFAULT '{}'::jsonb,
    status      TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'running', 'done', 'error')),
    result      JSONB,
    started_at  TIMESTAMPTZ,
    finished_at TIMESTAMPTZ
);
CREATE INDEX device_requests_open ON device_requests (id) WHERE status IN ('pending', 'running');

-- Outcome of the last individual read of each tag (written by a `verify` request).
ALTER TABLE tags
    ADD COLUMN last_test_at    TIMESTAMPTZ,
    ADD COLUMN last_test_ok    BOOLEAN,
    ADD COLUMN last_test_raw   INTEGER[],
    ADD COLUMN last_test_value DOUBLE PRECISION,
    ADD COLUMN last_test_error TEXT;

-- A test result describes one register layout: forget it when the layout changes (UI edit or
-- registers.yaml re-seed), so the page never shows a stale OK for a moved register.
CREATE FUNCTION tags_clear_test() RETURNS trigger AS $$
BEGIN
    IF NEW.address IS DISTINCT FROM OLD.address OR NEW.fc IS DISTINCT FROM OLD.fc
       OR NEW.dtype IS DISTINCT FROM OLD.dtype OR NEW.scale IS DISTINCT FROM OLD.scale THEN
        NEW.last_test_at := NULL;
        NEW.last_test_ok := NULL;
        NEW.last_test_raw := NULL;
        NEW.last_test_value := NULL;
        NEW.last_test_error := NULL;
    END IF;
    RETURN NEW;
END $$ LANGUAGE plpgsql;

CREATE TRIGGER tags_clear_test BEFORE UPDATE ON tags
    FOR EACH ROW EXECUTE FUNCTION tags_clear_test();
