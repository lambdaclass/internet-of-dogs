import {
  describeDog,
  formatCustody,
  formatReportKind,
  matchesReportsFilter,
  mergeCommunityReports,
} from '../src/domain/community';
import { communityReport } from '../test-utils/fixtures';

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
