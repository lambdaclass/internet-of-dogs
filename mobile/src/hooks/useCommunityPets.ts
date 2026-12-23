import { keepPreviousData, skipToken, useQuery } from '@tanstack/react-query';

import { communityPetsQuery } from '../api/queries';
import type { CommunityBoundingBox } from '../domain/types';
import { useServices } from '../services';

/**
 * Other owners' pets in the visible part of the map (`useVisibleAreas`), or
 * only the lost ones. Nothing is requested while `areas` is `null`. While the
 * next area loads the previous pets stay, so the pins do not blink at every
 * move.
 */
export function useCommunityPets(
  areas: CommunityBoundingBox[] | null,
  lostOnly: boolean,
) {
  const { api } = useServices();
  const query = communityPetsQuery(api, {
    lost_only: lostOnly,
    areas: areas ?? [],
  });
  return useQuery({
    ...query,
    queryFn: areas === null ? skipToken : query.queryFn,
    placeholderData: keepPreviousData,
  });
}
