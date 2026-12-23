-- 016: the LTE cells collars were attached to when they uploaded.
--
-- - cell_observations: at most one row per telemetry upload that carried a
--   "cell" member (protocol/README.md, section 3.3): the serving cell, its
--   radio measurements and up to six neighbor cells. observed_at is the
--   recorded_at of the newest point that upload stored. Hypertable
--   partitioned by observed_at, like telemetry.
--
-- A cell identity is a coarse location. These rows are private: only the
-- device's owner and platform admins can read them, and nothing copies them
-- into upload responses, the community projection, live events, webhooks or
-- push notifications. They go with their device (ON DELETE CASCADE).
--
-- Statements are idempotent (IF NOT EXISTS, if_not_exists).

CREATE TABLE IF NOT EXISTS cell_observations (
    id          UUID NOT NULL DEFAULT gen_random_uuid(),
    device_id   UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    observed_at TIMESTAMPTZ NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    rat         TEXT NOT NULL CHECK (rat IN ('lte_cat_m', 'nb_iot', 'lte', 'gsm')),
    mcc         SMALLINT NOT NULL CHECK (mcc >= 0 AND mcc <= 999),
    mnc         SMALLINT NOT NULL CHECK (mnc >= 0 AND mnc <= 999),
    tac         INTEGER NOT NULL CHECK (tac >= 0 AND tac <= 65535),
    cell_id     INTEGER NOT NULL CHECK (cell_id >= 0 AND cell_id <= 268435455),
    pci         SMALLINT CHECK (pci IS NULL OR (pci >= 0 AND pci <= 503)),
    earfcn      INTEGER CHECK (earfcn IS NULL OR (earfcn >= 0 AND earfcn <= 262143)),
    rsrp        SMALLINT CHECK (rsrp IS NULL OR (rsrp >= -156 AND rsrp <= -40)),
    rsrq        SMALLINT CHECK (rsrq IS NULL OR (rsrq >= -34 AND rsrq <= 3)),
    rssi        SMALLINT CHECK (rssi IS NULL OR (rssi >= -120 AND rssi <= -20)),
    sinr        SMALLINT CHECK (sinr IS NULL OR (sinr >= -30 AND sinr <= 40)),
    neighbors   JSONB NOT NULL DEFAULT '[]'::jsonb
                CHECK (jsonb_typeof(neighbors) = 'array' AND jsonb_array_length(neighbors) <= 6),
    PRIMARY KEY (device_id, observed_at, id)
);

SELECT create_hypertable('cell_observations', by_range('observed_at'), if_not_exists => TRUE);
