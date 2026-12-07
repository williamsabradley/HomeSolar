-- no-transaction
-- Unit 3: resolution tiers. Hierarchical continuous aggregates over `samples`:
--   samples_1m  <- samples (raw)
--   samples_15m <- samples_1m
--   samples_1h  <- samples_15m
--   samples_1d  <- samples_1h
-- Columns: bucket, tag_id, avg, min, max, last, count. `avg` in coarser tiers is the
-- count-weighted mean of the finer tier, so it equals the true mean of the raw samples.
--
-- Buckets are UTC-aligned (a cagg cannot take the runtime TZ setting). /api/series re-buckets
-- day-sized buckets into local days at query time, from samples_1h while it still covers the
-- range (see crates/server/src/tiering.rs).
--
-- Refresh policies use a FINITE start_offset: once materialized, an aggregate is never
-- recomputed from older source data, so the rollover job may drop old raw/finer chunks
-- without erasing coarser tiers -- PROVIDED it never drops source data inside the next tier's
-- refresh window (raw: newer than 3 days; 1m: 7 days; 15m: 30 days; 1h: 90 days), because a
-- refresh over an emptied window deletes those aggregates. Real-time aggregation
-- (materialized_only = false) makes the not-yet-materialized tail visible. History older than
-- the windows (pre-existing installs, back-fills) is materialized by tiering::catch_up.

CREATE MATERIALIZED VIEW samples_1m WITH (timescaledb.continuous, timescaledb.materialized_only = false) AS
SELECT time_bucket(INTERVAL '1 minute', ts) AS bucket,
       tag_id,
       avg(value)       AS avg,
       min(value)       AS min,
       max(value)       AS max,
       last(value, ts)  AS last,
       count(*)         AS count
FROM samples
GROUP BY 1, 2
WITH NO DATA;

CREATE MATERIALIZED VIEW samples_15m WITH (timescaledb.continuous, timescaledb.materialized_only = false) AS
SELECT time_bucket(INTERVAL '15 minutes', bucket) AS bucket,
       tag_id,
       sum(avg * count) / sum(count) AS avg,
       min(min)                      AS min,
       max(max)                      AS max,
       last(last, bucket)            AS last,
       sum(count)::bigint            AS count
FROM samples_1m
GROUP BY 1, 2
WITH NO DATA;

CREATE MATERIALIZED VIEW samples_1h WITH (timescaledb.continuous, timescaledb.materialized_only = false) AS
SELECT time_bucket(INTERVAL '1 hour', bucket) AS bucket,
       tag_id,
       sum(avg * count) / sum(count) AS avg,
       min(min)                      AS min,
       max(max)                      AS max,
       last(last, bucket)            AS last,
       sum(count)::bigint            AS count
FROM samples_15m
GROUP BY 1, 2
WITH NO DATA;

CREATE MATERIALIZED VIEW samples_1d WITH (timescaledb.continuous, timescaledb.materialized_only = false) AS
SELECT time_bucket(INTERVAL '1 day', bucket) AS bucket,
       tag_id,
       sum(avg * count) / sum(count) AS avg,
       min(min)                      AS min,
       max(max)                      AS max,
       last(last, bucket)            AS last,
       sum(count)::bigint            AS count
FROM samples_1h
GROUP BY 1, 2
WITH NO DATA;

SELECT add_continuous_aggregate_policy('samples_1m',
    start_offset => INTERVAL '3 days', end_offset => INTERVAL '1 minute',
    schedule_interval => INTERVAL '1 minute');
SELECT add_continuous_aggregate_policy('samples_15m',
    start_offset => INTERVAL '7 days', end_offset => INTERVAL '15 minutes',
    schedule_interval => INTERVAL '5 minutes');
SELECT add_continuous_aggregate_policy('samples_1h',
    start_offset => INTERVAL '30 days', end_offset => INTERVAL '1 hour',
    schedule_interval => INTERVAL '15 minutes');
SELECT add_continuous_aggregate_policy('samples_1d',
    start_offset => INTERVAL '90 days', end_offset => INTERVAL '1 day',
    schedule_interval => INTERVAL '1 hour');
