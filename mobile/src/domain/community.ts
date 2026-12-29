/**
 * What a list of community pets or reports contains: the areas and the filter
 * it was asked for. Shared by the queries and by whatever changes their
 * results (live updates, one's own reports), which must decide whether a pet
 * or a report belongs in a list. Pure.
 */

import {
  boxContains,
  distanceMeters,
  normalizeCoordinate,
  type Coordinate,
} from './geo';
import type {
  CollarAnswer,
  CommunityBoundingBox,
  CommunityPet,
  CommunityReport,
  CommunityReportDetail,
  CommunityReportKind,
  CommunityReportPatch,
  CustodyState,
  DogSize,
  Rfc3339,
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

/** What the community map has pins for. */
export type MapItem = CommunityPet | CommunityReport;

/** Somebody misses this one: a pet reported lost, or the report of a lost dog. */
export const isLostItem = (item: MapItem): boolean =>
  'pet_id' in item ? item.is_lost : item.kind === 'lost';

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
    report.status === 'active' &&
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

/** What a report can be linked with: somebody misses the dog, somebody has it. */
export const oppositeKind = (kind: CommunityReportKind): CommunityReportKind =>
  kind === 'lost' ? 'found' : 'lost';

export interface LinkCandidate {
  report: CommunityReport;
  distanceM: number;
}

/**
 * The reports that may be of the same dog as `report`, as the server takes
 * them: active, and of the other kind. The nearest one first.
 */
export function linkCandidates(
  report: Pick<CommunityReport, 'kind' | 'latitude' | 'longitude'>,
  reports: readonly CommunityReport[],
): LinkCandidate[] {
  return reports
    .filter(other => other.status === 'active' && other.kind !== report.kind)
    .map(other => ({ report: other, distanceM: distanceMeters(report, other) }))
    .sort((a, b) => a.distanceM - b.distanceM);
}

/** What the form of a report edits, as the API takes it. */
export type CommunityReportEdit = Required<
  Omit<CommunityReportPatch, 'latitude' | 'longitude' | 'observed_at'>
> & {
  /** Where the map was tapped, or the report's own place. */
  place: Coordinate;
  /** `null`: the report's own time. */
  observed_at: Rfc3339 | null;
};

/**
 * The patch that turns `report` into `edit`: only what the person changed, so
 * that saving undoes no other change and is not refused for a value the
 * server would not take any more, like a date over a year ago. `null` when
 * there is nothing to save.
 */
export function reportChanges(
  report: CommunityReportDetail,
  { place, observed_at, ...fields }: CommunityReportEdit,
): CommunityReportPatch | null {
  const moved =
    place.latitude !== report.latitude || place.longitude !== report.longitude;
  const patch: CommunityReportPatch = {
    ...Object.fromEntries(
      Object.entries(fields).filter(
        ([name, value]) => value !== report[name as keyof typeof fields],
      ),
    ),
    ...(moved ? normalizeCoordinate(place) : null),
    ...(observed_at === null ? null : { observed_at }),
  };
  return Object.keys(patch).length === 0 ? null : patch;
}

const REPORT_KIND_LABELS: Record<CommunityReportKind, string> = {
  lost: 'Lost dog',
  found: 'Found dog',
};

export function formatReportKind(kind: CommunityReportKind): string {
  return REPORT_KIND_LABELS[kind];
}

/** The wording of these three follows the web app's `lost-found.js`. */
const DOG_SIZE_LABELS: Record<DogSize, string> = {
  small: 'Small',
  medium: 'Medium',
  large: 'Large',
  unknown: 'Size unknown',
};

const COLLAR_LABELS: Record<CollarAnswer, string> = {
  yes: 'Wearing a collar',
  no: 'No collar',
  unknown: 'Not sure about a collar',
};

const CUSTODY_LABELS: Record<CustodyState, string> = {
  with_finder: 'Safe with the person who found it',
  roaming: 'Still loose in the area',
};

/** What the dog looks like: `Medium · Beagle · Brown and white · No collar` */
export function describeDog(
  report: Pick<CommunityReport, 'size' | 'breed' | 'colors' | 'has_collar'>,
): string {
  return [
    DOG_SIZE_LABELS[report.size],
    report.breed,
    report.colors,
    COLLAR_LABELS[report.has_collar],
  ]
    .filter(part => part !== null)
    .join(' · ');
}

/** How long ago a dog was seen, in hours: close enough, and no date to type. */
export const HOURS_AGO = [0, 1, 6, 24, 72] as const;

/** `Now`, `6 h`, `3 d` */
export const formatHoursAgo = (hours: number): string =>
  hours === 0 ? 'Now' : hours < 24 ? `${hours} h` : `${hours / 24} d`;

export const hoursAgoToTimestamp = (hours: number): Rfc3339 =>
  new Date(Date.now() - hours * 3600_000).toISOString();

export function formatCustody(state: CustodyState): string {
  return CUSTODY_LABELS[state];
}
