-- Unit 4: native TimescaleDB compression for raw samples. Chunks older than 7 days are compressed
-- (segmented per tag, ordered by time), which typically shrinks them 10-20x and stretches how much
-- history fits under the storage cap. Late inserts into compressed chunks are still supported.
ALTER TABLE samples SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'tag_id',
    timescaledb.compress_orderby = 'ts DESC'
);
SELECT add_compression_policy('samples', INTERVAL '7 days', if_not_exists => true);
