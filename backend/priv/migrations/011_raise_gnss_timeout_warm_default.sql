-- 011: raise the default gnss_timeout_warm_s from 45 to 75 seconds.
--
-- Raise default gnss_timeout_warm_s from 45 to 75 seconds based on
-- physical SIM7080G field-walk TTFF measurements after DC3 deep sleep
-- (docs/hardware-field-walk.md): with the modem supply off during deep
-- sleep, the receiver took about 33 to 48 s to a fix, so a 45 s warm
-- timeout cost whole wakes.
--
-- Only the column default changes, so only devices created from now on get
-- 75 (DeviceConfig.default/1 matches it). Existing rows keep their stored
-- value: changing them here would bypass config_version, and a collar only
-- applies a configuration whose version is newer than its own.
-- 75 <= 90 (the gnss_timeout_cold_s default), so devices_gnss_timeouts_order
-- holds for new rows.
--
-- The statement is idempotent.

ALTER TABLE devices
    ALTER COLUMN gnss_timeout_warm_s SET DEFAULT 75;
