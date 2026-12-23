/**
 * What a list of community pets or reports contains: the areas and the filter
 * it was asked for. Shared by the queries and by whatever changes their
 * results (live updates, one's own reports), which must decide whether a pet
 * or a report belongs in a list. Pure.
 */

import { boxContains } from './geo';
import type {
  CommunityBoundingBox,
  CommunityPet,
  CommunityReport,
  CommunityReportKind,
} from './types';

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

export interface CommunityReportsFilter {
  /** `null`: both kinds. */
  kind: CommunityReportKind | null;
  /** As in `CommunityFilter`. */
  areas: readonly CommunityBoundingBox[];
}

export function matchesReportsFilter(
  report: CommunityReport,
  filter: CommunityReportsFilter,
): boolean {
  return (
    report.status === 'open' &&
    (filter.kind === null || filter.kind === report.kind) &&
    filter.areas.some(area => boxContains(area, report))
  );
}

/**
 * The reports of several replies as one list, each once: one exactly on the
 * edge of two areas is in both.
 */
export function mergeCommunityReports(
  lists: readonly (readonly CommunityReport[])[],
): CommunityReport[] {
  return [...new Map(lists.flat().map(report => [report.id, report])).values()];
}

const REPORT_KIND_LABELS: Record<CommunityReportKind, string> = {
  lost: 'Lost dog',
  found: 'Found dog',
};

export function formatReportKind(kind: CommunityReportKind): string {
  return REPORT_KIND_LABELS[kind];
}
