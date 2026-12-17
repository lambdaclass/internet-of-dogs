-- 005: polygon safe zones alongside circles.
--
-- - safe_zones.shape: 'circle' (the only kind before this migration, so every
--   existing row becomes a circle) or 'polygon'.
-- - safe_zones.boundary: the polygon of a 'polygon' zone, NULL for circles.
--   Rings are validated before they are stored (see
--   src/pet_tracker/domain/polygon.gleam and src/pet_tracker/db/safe_zones.gleam):
--   closed, simple, non-degenerate, less than 180 degrees of longitude wide,
--   ST_IsValid in planar coordinates (shifted to 0..360 when the ring crosses
--   the antimeridian), and stored counter-clockwise.
-- - center_lat, center_lng, radius_m and center lose NOT NULL: polygon rows
--   store NULL there. safe_zones_shape_fields_check keeps each row's columns
--   consistent with its shape. The range checks of 001 still apply to the
--   circle columns (a CHECK passes on NULL).
--
-- Statements are idempotent (IF NOT EXISTS, DROP NOT NULL, and DROP ... IF
-- EXISTS before ADD).

ALTER TABLE safe_zones
    ADD COLUMN IF NOT EXISTS shape TEXT NOT NULL DEFAULT 'circle'
        CHECK (shape IN ('circle', 'polygon')),
    ADD COLUMN IF NOT EXISTS boundary GEOGRAPHY(POLYGON, 4326);

ALTER TABLE safe_zones
    ALTER COLUMN center_lat DROP NOT NULL,
    ALTER COLUMN center_lng DROP NOT NULL,
    ALTER COLUMN radius_m DROP NOT NULL,
    ALTER COLUMN center DROP NOT NULL;

ALTER TABLE safe_zones DROP CONSTRAINT IF EXISTS safe_zones_shape_fields_check;
ALTER TABLE safe_zones ADD CONSTRAINT safe_zones_shape_fields_check
    CHECK (
        (shape = 'circle' AND center_lat IS NOT NULL AND center_lng IS NOT NULL
            AND radius_m IS NOT NULL AND center IS NOT NULL AND boundary IS NULL)
        OR
        (shape = 'polygon' AND boundary IS NOT NULL AND center_lat IS NULL
            AND center_lng IS NULL AND radius_m IS NULL AND center IS NULL)
    );

CREATE INDEX IF NOT EXISTS idx_safe_zones_boundary_gist
    ON safe_zones USING GIST (boundary) WHERE boundary IS NOT NULL;
