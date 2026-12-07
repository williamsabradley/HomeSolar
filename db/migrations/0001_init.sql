-- HomeSolar core schema. Work units add migrations numbered 01NN_<unit>.sql (NN = unit number).
CREATE EXTENSION IF NOT EXISTS timescaledb;

-- One row per Modbus register/measurement. Seeded/upserted from registers.yaml by `key`.
CREATE TABLE tags (
    id          SERIAL PRIMARY KEY,
    key         TEXT NOT NULL UNIQUE,          -- stable slug used in code, e.g. 'pv_power'
    name        TEXT NOT NULL,
    grp         TEXT NOT NULL DEFAULT 'other', -- essential | pv | grid | battery | energy | system
    address     INTEGER NOT NULL,              -- register start offset
    fc          SMALLINT NOT NULL DEFAULT 4,   -- 3 = holding, 4 = input
    dtype       TEXT NOT NULL,                 -- u16 | i16 | u32 | i32
    scale       DOUBLE PRECISION NOT NULL DEFAULT 1,
    unit        TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT 'gauge' CHECK (kind IN ('gauge','counter','daily','state')),
    enabled     BOOLEAN NOT NULL DEFAULT TRUE,
    verified    BOOLEAN NOT NULL DEFAULT FALSE,
    description TEXT NOT NULL DEFAULT '',
    -- 'modbus' = read from the inverter; 'virtual' = computed by the collector from `expression`
    source      TEXT NOT NULL DEFAULT 'modbus' CHECK (source IN ('modbus','virtual')),
    expression  TEXT,                          -- e.g. 'pv1_power * 0.1' (virtual tags only)
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Raw time series (highest resolution tier).
CREATE TABLE samples (
    ts      TIMESTAMPTZ NOT NULL,
    tag_id  INTEGER NOT NULL,
    value   DOUBLE PRECISION NOT NULL
);
SELECT create_hypertable('samples', 'ts', chunk_time_interval => INTERVAL '1 day');
CREATE INDEX samples_tag_ts ON samples (tag_id, ts DESC);

-- Last known value per tag, upserted by the collector every poll.
CREATE TABLE tag_latest (
    tag_id  INTEGER PRIMARY KEY REFERENCES tags(id) ON DELETE CASCADE,
    ts      TIMESTAMPTZ NOT NULL,
    value   DOUBLE PRECISION NOT NULL
);

-- Key/value settings (JSON). Known keys: 'modbus', 'storage', 'collector_status'.
CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value      JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE users (
    id            SERIAL PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- User-built dashboards/pages. `widgets` is a JSON array of WidgetDef (see API.md).
CREATE TABLE dashboards (
    id         SERIAL PRIMARY KEY,
    slug       TEXT NOT NULL UNIQUE,
    title      TEXT NOT NULL,
    position   INTEGER NOT NULL DEFAULT 0,
    widgets    JSONB NOT NULL DEFAULT '[]',
    options    JSONB NOT NULL DEFAULT '{}',   -- e.g. {"range": "24h", "refresh_s": 30}
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Saved ad-hoc trends (Trend explorer).
CREATE TABLE saved_trends (
    id         SERIAL PRIMARY KEY,
    name       TEXT NOT NULL,
    config     JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Status / fault / system event log.
CREATE TABLE events (
    id       BIGSERIAL PRIMARY KEY,
    ts       TIMESTAMPTZ NOT NULL DEFAULT now(),
    severity TEXT NOT NULL DEFAULT 'info' CHECK (severity IN ('info','warning','fault')),
    source   TEXT NOT NULL,                  -- 'status' | 'fault' | 'derating' | 'collector' | 'system'
    code     INTEGER,
    message  TEXT NOT NULL,
    data     JSONB NOT NULL DEFAULT '{}',
    cleared_at TIMESTAMPTZ
);
CREATE INDEX events_ts ON events (ts DESC);
