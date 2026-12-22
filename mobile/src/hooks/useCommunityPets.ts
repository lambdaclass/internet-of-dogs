import { useMemo } from 'react';
import { keepPreviousData, skipToken, useQuery } from '@tanstack/react-query';

import { communityPetsQuery } from '../api/queries';
import { boundingBoxesForRegion, type MapRegion } from '../domain/geo';
import { useServices } from '../services';
import { useDebouncedValue } from './useDebouncedValue';

/** A map being dragged or zoomed reports several regions in a row. */
export const REGION_DEBOUNCE_MS = 400;

/**
 * Other owners' pets in the visible part of the map, or only the lost ones.
 * Nothing is requested while `region` is `null`. While the next area loads
 * the previous pets stay, so the pins do not blink at every move.
 */
export function useCommunityPets(region: MapRegion | null, lostOnly: boolean) {
  const { api } = useServices();
  const settled = useDebouncedValue(region, REGION_DEBOUNCE_MS);
  const filter = useMemo(
    () => ({
      lost_only: lostOnly,
      areas: settled === null ? [] : boundingBoxesForRegion(settled),
    }),
    [settled, lostOnly],
  );
  const query = communityPetsQuery(api, filter);
  return useQuery({
    ...query,
    queryFn: settled === null ? skipToken : query.queryFn,
    placeholderData: keepPreviousData,
  });
}
