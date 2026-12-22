/**
 * What a list of community pets contains: the areas and the filter it was
 * asked for. Shared by the query and by the live updates, which must decide
 * whether a pet that appeared or moved belongs in a list. Pure.
 */

import { boxContains } from './geo';
import type { CommunityBoundingBox, CommunityPet } from './types';

export interface CommunityFilter {
  lost_only: boolean;
  /** One box, or two when the visible area crosses the antimeridian. */
  areas: readonly CommunityBoundingBox[];
}

export function matchesCommunityFilter(
  pet: CommunityPet,
  filter: CommunityFilter,
): boolean {
  return (
    (pet.is_lost || !filter.lost_only) &&
    filter.areas.some(area => boxContains(area, pet))
  );
}

/**
 * The pets of several replies as one list, each pet once: in its latest
 * version, since it may have moved from one area to the other in between.
 */
export function mergeCommunityPets(
  lists: readonly (readonly CommunityPet[])[],
): CommunityPet[] {
  const byId = new Map<string, CommunityPet>();
  for (const pet of lists.flat()) {
    const known = byId.get(pet.pet_id);
    if (
      known === undefined ||
      Date.parse(pet.recorded_at) > Date.parse(known.recorded_at)
    ) {
      byId.set(pet.pet_id, pet);
    }
  }
  return [...byId.values()];
}
