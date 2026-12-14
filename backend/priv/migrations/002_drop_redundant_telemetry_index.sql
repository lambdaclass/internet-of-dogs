-- 002: drop the redundant (device_id, recorded_at DESC) telemetry index.
--
-- PRIMARY KEY (device_id, recorded_at) already maintains a B-tree index on the
-- same columns, and PostgreSQL scans B-tree indexes backwards efficiently, so
-- the latest-position query (ORDER BY recorded_at DESC) and the history query
-- (ORDER BY recorded_at ASC) are both served by the primary key. The extra
-- index only added write and storage overhead to every telemetry chunk.
DROP INDEX IF EXISTS idx_telemetry_device_recorded_desc;
