import {
  describeDog,
  formatCustody,
  formatReportKind,
  isLostItem,
  linkCandidates,
  matchesReportsFilter,
  mergeCommunityReports,
  reportChanges,
  type CommunityReportEdit,
} from '../src/domain/community';
import {
  communityPet,
  communityReport,
  reportDetail,
} from '../test-utils/fixtures';

const HERE = { min_lat: -35, max_lat: -34, min_lng: -59, max_lng: -58 };
const FIJI = { min_lat: -18, max_lat: -16, min_lng: 177, max_lng: 180 };

const lost = communityReport('lost');
const found = communityReport('found', { kind: 'found' });

describe('matchesReportsFilter', () => {
  it('takes both kinds, or one', () => {
    const both = { kind: null, areas: [HERE] };
    expect(matchesReportsFilter(lost, both)).toBe(true);
    expect(matchesReportsFilter(found, both)).toBe(true);
    const lostOnly = { kind: 'lost', areas: [HERE] } as const;
    expect(matchesReportsFilter(lost, lostOnly)).toBe(true);
    expect(matchesReportsFilter(found, lostOnly)).toBe(false);
  });

  it('takes what is in any of the areas', () => {
    expect(matchesReportsFilter(lost, { kind: null, areas: [FIJI] })).toBe(
      false,
    );
    expect(
      matchesReportsFilter(lost, { kind: null, areas: [FIJI, HERE] }),
    ).toBe(true);
    expect(matchesReportsFilter(lost, { kind: null, areas: [] })).toBe(false);
  });

  it.each(['reunited', 'expired', 'removed'] as const)(
    'takes only active ones, not %s',
    status => {
      expect(
        matchesReportsFilter(communityReport('done', { status }), {
          kind: null,
          areas: [HERE],
        }),
      ).toBe(false);
    },
  );
});

it('merges replies, with each report once and in order', () => {
  const again = { ...lost };
  expect(mergeCommunityReports([[lost, found], [again]])).toEqual([
    lost,
    found,
  ]);
  expect(mergeCommunityReports([])).toEqual([]);
});

it('tells the lost ones, pets or reports', () => {
  expect(isLostItem(lost)).toBe(true);
  expect(isLostItem(found)).toBe(false);
  expect(isLostItem(communityPet('kira', 'Kira', { is_lost: true }))).toBe(
    true,
  );
  expect(isLostItem(communityPet('toby', 'Toby'))).toBe(false);
});

it('finds what a report can be linked with, the nearest first', () => {
  const at = (id: string, latitude: number, overrides = {}) =>
    communityReport(id, { kind: 'found', latitude, ...overrides });
  const reports = [
    at('north', -34.4),
    at('here', lost.latitude),
    at('expired', lost.latitude, { status: 'expired' }),
    at('south', -34.7),
    at('lost-too', lost.latitude, { kind: 'lost' }),
  ];
  const ids = (report: typeof lost) =>
    linkCandidates(report, reports).map(candidate => candidate.report.id);
  expect(ids(lost)).toEqual(['here', 'south', 'north']);
  expect(ids(found)).toEqual(['lost-too']);
  expect(
    linkCandidates(lost, reports).map(({ distanceM }) => Math.round(distanceM)),
  ).toEqual([0, 11_120, 22_239]);
  // The caller's list keeps its order.
  expect(reports[0]?.id).toBe('north');
});

describe('reportChanges', () => {
  // More digits than `normalizeCoordinate` keeps: posted from somewhere else.
  const report = reportDetail(
    communityReport('mine', { latitude: -34.60000049, breed: 'Beagle' }),
    { contact_info: '555-0100' },
  );
  const same: CommunityReportEdit = {
    pet_name: 'Bobby',
    size: 'medium',
    colors: 'Brown',
    breed: 'Beagle',
    has_collar: 'unknown',
    custody_state: null,
    description: 'Shy, with a red scarf',
    location_note: null,
    contact_name: null,
    contact_info: '555-0100',
    place: { latitude: -34.60000049, longitude: -58.38 },
    observed_at: null,
  };

  it('is nothing for the same report', () => {
    expect(reportChanges(report, same)).toBeNull();
  });

  it('has only what changed, and clears with null', () => {
    expect(
      reportChanges(report, {
        ...same,
        colors: 'Black',
        breed: null,
        contact_name: 'Ana',
      }),
    ).toEqual({ colors: 'Black', breed: null, contact_name: 'Ana' });
  });

  it('moves the place with both coordinates, as the API takes them', () => {
    expect(
      reportChanges(report, {
        ...same,
        place: { latitude: -34.60000049, longitude: -418.41 },
      }),
    ).toEqual({ latitude: -34.6, longitude: -58.41 });
  });

  it('has the time only when another one was chosen', () => {
    const observed_at = '2026-12-28T12:00:00.000Z';
    expect(reportChanges(report, { ...same, observed_at })).toEqual({
      observed_at,
    });
  });
});

it('names the kinds', () => {
  expect(formatReportKind('lost')).toBe('Lost dog');
  expect(formatReportKind('found')).toBe('Found dog');
});

it('describes a dog, without what nobody said', () => {
  expect(describeDog(lost)).toBe('Medium · Brown · Not sure about a collar');
  expect(
    describeDog({
      size: 'small',
      breed: 'Beagle',
      colors: 'Brown and white',
      has_collar: 'yes',
    }),
  ).toBe('Small · Beagle · Brown and white · Wearing a collar');
});

it('says where a found dog is', () => {
  expect(formatCustody('with_finder')).toBe(
    'Safe with the person who found it',
  );
  expect(formatCustody('roaming')).toBe('Still loose in the area');
});
