import { useMemo } from 'react';

import { boundingBoxesForRegion, type MapRegion } from '../domain/geo';
import type { CommunityBoundingBox } from '../domain/types';
import { useDebouncedValue } from './useDebouncedValue';

/** A map being dragged or zoomed reports several regions in a row. */
export const REGION_DEBOUNCE_MS = 400;

/**
 * What the map shows once it stops moving, as the boxes the API takes: one,
 * or two across the antimeridian. `null` while `region` is.
 */
export function useVisibleAreas(
  region: MapRegion | null,
): CommunityBoundingBox[] | null {
  const settled = useDebouncedValue(region, REGION_DEBOUNCE_MS);
  return useMemo(
    () => (settled === null ? null : boundingBoxesForRegion(settled)),
    [settled],
  );
}
