/** Reports of lost and found dogs that wear no collar, and changing one's own. */

import {
  keepPreviousData,
  skipToken,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';

import { communityReportsQuery } from '../api/queries';
import { queryKeys } from '../api/queryKeys';
import {
  matchesReportsFilter,
  type CommunityReportsFilter,
} from '../domain/community';
import type {
  CommunityBoundingBox,
  CommunityReport,
  CommunityReportCreatePayload,
  CommunityReportsResponse,
} from '../domain/types';
import { useServices } from '../services';
import { alertFailure } from '../ui/alertFailure';

/** The open reports in the visible part of the map, like `useCommunityPets`. */
export function useCommunityReports(
  areas: CommunityBoundingBox[] | null,
  lostOnly: boolean,
) {
  const { api } = useServices();
  const query = communityReportsQuery(api, {
    kind: lostOnly ? 'lost' : null,
    areas: areas ?? [],
  });
  return useQuery({
    ...query,
    queryFn: areas === null ? skipToken : query.queryFn,
    placeholderData: keepPreviousData,
  });
}

/**
 * Put `report` in the lists it belongs to and take it out of the others, at
 * once. The live socket says nothing about reports, so the lists on screen are
 * then asked for again.
 */
function applyReport(queryClient: QueryClient, report: CommunityReport): void {
  const scope = { queryKey: queryKeys.communityReportsScope };
  const lists = queryClient.getQueriesData<CommunityReportsResponse>(scope);
  for (const [queryKey, data] of lists) {
    if (data === undefined) {
      continue;
    }
    // See `queryKeys.communityReports`.
    const filter = queryKey[2] as CommunityReportsFilter;
    const others = data.reports.filter(({ id }) => id !== report.id);
    queryClient.setQueryData<CommunityReportsResponse>(queryKey, {
      ...data,
      reports: matchesReportsFilter(report, filter)
        ? [report, ...others]
        : others,
    });
  }
  queryClient.invalidateQueries(scope);
}

export function useCreateCommunityReport() {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (payload: CommunityReportCreatePayload) =>
      api.createCommunityReport(payload),
    onSuccess: report => applyReport(queryClient, report),
  });
}

/** Take one's own report off the map: the dog is home, or with its owner. */
export function useResolveCommunityReport({ id }: CommunityReport) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.resolveCommunityReport(id),
    onSuccess: report => applyReport(queryClient, report),
    onError: error => alertFailure('Could not resolve the report', error),
  });
}
